//! The run loop shared by the three HeTu programs: load, encode, then the selected stages.
//!
//! | stage | what | output |
//! |-------|------|--------|
//! | 1 | all-pair reachability (NP-Net or TopoNet) | `<output>/<program>.csv` |
//! | 2 | full-space blackhole & loop detection (Algorithm S5, [`crate::detect`]) | `<output>/detect.csv`, `<output>/detect_summary.csv` |
//! | 3 | path tracing and rule localization ([`crate::locate`]) | `<output>/locate.txt`, `<output>/locate_times.csv` |
//!
//! Stages 1 and 2 need only the encoded network and are independent of each other. Stage 3
//! explains blackholes and loops from stage 2's full-space results (and reachable pairs
//! from stage 1 when stage 1 is enabled). Encoding switches to full-space LPM mode
//! automatically when stage 2 runs, and records per-rule hits only when stage 3 runs.

use crate::config::{result_path, CommonArgs, DetectOptions, PairOptions, Stages, Tuning};
use crate::model::dataset::Dataset;
use crate::model::metrics::{purge_allocator, ResultRow};
use crate::model::space;
use crate::detect::backward::detect_domain;
use crate::detect::graph::DetectGraph;
use crate::encode::{encode_dataset, EncodeMode, EncodeOptions, EncodedNetwork};
use crate::locate::rule_locate::{locate_rules, RuleHitSummary};
use crate::locate::{
    explain_failure, explain_reach, reach_space_to, Explained, FailKind, Locator, Terminal,
};
use crate::verify::{
    take_unreachable_pairs, verify_reachability, watch_unreachable_pairs, VerifyMode,
};
use biodivine_lib_bdd::Bdd;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Header bits per packet (IPv4 prefixes are encoded into the top 32 bits).
pub const IP_BITS: usize = 128;

/// A HeTu variant: an encoder combined with a verifier.
#[derive(Debug, Clone, Copy)]
pub struct Variant {
    pub program: &'static str,
    pub encode: EncodeMode,
    pub verify: VerifyMode,
}

pub const HETU: Variant = Variant {
    program: "hetu",
    encode: EncodeMode::NpBdd,
    verify: VerifyMode::NpNet,
};

pub const HETU_WO_NPBDD: Variant = Variant {
    program: "hetu-wo-npbdd",
    encode: EncodeMode::Plain,
    verify: VerifyMode::NpNet,
};

pub const HETU_WO_NPNET: Variant = Variant {
    program: "hetu-wo-npnet",
    encode: EncodeMode::NpBdd,
    verify: VerifyMode::TopoNet,
};

/// Runs `variant` on every selected dataset.
pub fn run(variant: Variant, args: &CommonArgs) -> ExitCode {
    let datasets = match args.datasets() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let stages = match args.stages() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let detect_options = match DetectOptions::from_env() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pair_options = match PairOptions::from_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(threads) = args.threads {
        if let Err(e) = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
        {
            eprintln!("warning: cannot set the thread count: {e}");
        }
    }
    let tuning = Tuning::from_env();
    let full_space = detect_options.full_space.unwrap_or(stages.detect);
    let out_path = result_path(&args.output, variant.program);
    println!(
        "{} | threads={} | reach={} detect={} locate={} full_space={}",
        variant.program,
        rayon::current_num_threads(),
        stages.reach as u8,
        stages.detect as u8,
        stages.locate as u8,
        full_space as u8
    );
    println!("Output: {}", out_path.display());

    let several = datasets.len() > 1;
    for spec in datasets {
        println!("Running {} ({})", spec.name, spec.dir.display());
        space::init(IP_BITS);
        let dataset = Dataset::new(&spec.dir.to_string_lossy());
        let options = EncodeOptions {
            mode: variant.encode,
            full_space,
            record_rule_hits: stages.locate,
            progress: args.progress,
        };
        let (network, rules) = encode_dataset(&dataset, &options, |rules, route_bytes| {
            if variant.encode == EncodeMode::NpBdd {
                crate::np_bdd::set_table_config(tuning.table_config(route_bytes));
                crate::np_bdd::configure_bounds(rules, Some(&crate::np_bdd::DEFAULT_BOUNDS));
                println!(
                    "NP-BDD table: {:.0} MB (route files {:.1} MB), ephemeral={} revive={}",
                    tuning.table_mb_for(route_bytes),
                    route_bytes as f64 / 1024.0 / 1024.0,
                    tuning.ephemeral,
                    tuning.revive
                );
            }
        });
        println!("Rules: {rules}");

        if stages.locate && stages.reach {
            watch_unreachable_pairs(trace_dst_names(&network, &pair_options));
        }
        if stages.reach {
            let meter = StageMeter::start();
            let verify = if args.encode_only {
                Default::default()
            } else {
                verify_reachability(&network, variant.verify)
            };
            meter.finish("Stage 1 (reachability)");
            let row = ResultRow {
                dataset: spec.name.clone(),
                reachable: verify.reachable,
                unreachable: verify.unreachable,
            };
            row.print();
            if let Err(e) = row.append_to(&out_path) {
                eprintln!("error: cannot write {}: {e}", out_path.display());
                return ExitCode::FAILURE;
            }
        }

        // Pairs that stage 1 found unreachable, among the destinations stage 3 traces.
        let unreachable = take_unreachable_pairs();
        if !args.encode_only && stages.detect {
            let dir = if several {
                args.output.join(&spec.name)
            } else {
                args.output.clone()
            };
            if let Err(e) = run_stages_2_3(
                &network,
                stages,
                &detect_options,
                &pair_options,
                &unreachable,
                &dir,
            ) {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
        drop(network);
    }
    println!("Finished");
    ExitCode::SUCCESS
}

/// Node ids of the selected sources and stage 3 reachable-path pairs.
struct Selection {
    /// Sources reported by stage 2 and traced for S5 failures in stage 3.
    detect_srcs: Vec<u32>,
    /// Pairs traced for REACH in stage 3, grouped by destination (sorted by name).
    pairs: BTreeMap<u32, Vec<u32>>,
}

impl Selection {
    fn new(network: &EncodedNetwork, g: &DetectGraph, opts: &PairOptions) -> Result<Self, String> {
        let id = |name: &str| {
            g.name_id(name)
                .ok_or_else(|| format!("device {name} is not in the forwarding graph"))
        };
        let mut dsts: Vec<u32> = network
            .packet_space_by_device
            .iter()
            .filter(|(_, b)| !b.is_false())
            .filter_map(|(n, _)| g.name_id(n))
            .collect();
        dsts.sort_unstable();
        let mut all_srcs: Vec<u32> = network
            .edge_devices
            .iter()
            .filter_map(|n| g.name_id(n))
            .collect();
        all_srcs.sort_unstable();

        if let Some(list) = &opts.pairs {
            let mut pairs: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            let mut sel_srcs: Vec<u32> = Vec::new();
            for (s, d) in list {
                let (s, t) = (id(s)?, id(d)?);
                if !dsts.contains(&t) {
                    return Err(format!("{d} has no destination packet space"));
                }
                sel_srcs.push(s);
                if s != t {
                    pairs.entry(t).or_default().push(s);
                }
            }
            sel_srcs.sort_unstable();
            sel_srcs.dedup();
            for v in pairs.values_mut() {
                v.sort_unstable();
                v.dedup();
            }
            return Ok(Selection {
                detect_srcs: sel_srcs,
                pairs,
            });
        }

        let srcs: Vec<u32> = match &opts.src {
            Some(name) => vec![id(name)?],
            None => all_srcs,
        };
        let picked_dsts: Vec<u32> = match opts.dst.as_deref() {
            Some("*") => dsts.clone(),
            Some(name) => {
                let t = id(name)?;
                if !dsts.contains(&t) {
                    return Err(format!("{name} has no destination packet space"));
                }
                vec![t]
            }
            None => dsts.iter().take(1).copied().collect(),
        };
        let pairs = picked_dsts
            .into_iter()
            .map(|t| (t, srcs.iter().copied().filter(|&s| s != t).collect()))
            .collect();
        Ok(Selection {
            detect_srcs: srcs,
            pairs,
        })
    }
}

/// Names of the destinations that stage 3 traces for REACH, chosen as in [`Selection::new`].
fn trace_dst_names(network: &EncodedNetwork, opts: &PairOptions) -> HashSet<String> {
    let mut dsts: Vec<&str> = network
        .packet_space_by_device
        .iter()
        .filter(|(_, b)| !b.is_false())
        .map(|(n, _)| n.as_ref())
        .collect();
    dsts.sort_unstable();
    let picked: Vec<&str> = match (&opts.pairs, opts.dst.as_deref()) {
        (Some(list), _) => list.iter().map(|(_, d)| d.as_str()).collect(),
        (None, Some("*")) => dsts,
        (None, Some(name)) => vec![name],
        (None, None) => dsts.into_iter().take(1).collect(),
    };
    picked.into_iter().map(String::from).collect()
}

struct SrcSummary {
    src: u32,
    bh_ipv4: u64,
    loop_ipv4: u64,
    bh_in_ep_ipv4: u64,
    loop_in_ep_ipv4: u64,
    bh_null_ipv4: u64,
}

fn run_stages_2_3(
    network: &EncodedNetwork,
    stages: Stages,
    detect_opts: &DetectOptions,
    opts: &PairOptions,
    unreachable: &HashSet<(String, String)>,
    dir: &Path,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let t0 = Instant::now();
    let (g, used_ps_delivery) = DetectGraph::with_delivery(network, detect_opts.delivery);
    let rix = g.reverse_index();
    let sel = Selection::new(network, &g, opts)?;
    println!(
        "Forwarding graph: nodes={} edges={} delivery={} ({:.1} ms)",
        g.n(),
        g.edge_count(),
        if used_ps_delivery {
            "packet-space"
        } else {
            "self-rules"
        },
        t0.elapsed().as_secs_f64() * 1000.0
    );

    // Source mask for Algorithm S6/S8: every edge device in the forwarding graph.
    let mut src_mask = vec![false; g.n()];
    for name in &network.edge_devices {
        if let Some(id) = g.name_id(name) {
            src_mask[id as usize] = true;
        }
    }
    let h_ep = network.all_space.as_ref();

    // Stage 2: Algorithm S5 blackhole and loop detection over the destination header space
    // H_EP (falling back to the full IPv4 space if no endpoint packet spaces are present).
    let domain_h = h_ep.unwrap_or(&g.bdd_true);
    let d = {
        let meter = StageMeter::start();
        let t_det = Instant::now();
        let d = detect_domain(&g, &rix, &src_mask, domain_h, detect_opts.stop_at_edge);
        let det_ms = t_det.elapsed().as_secs_f64() * 1000.0;
        meter.finish("Stage 2 (detection)");

        let rows: Vec<SrcSummary> = sel
            .detect_srcs
            .par_iter()
            .map(|&s| {
                let bs = &d.b[s as usize];
                let ls = &d.l[s as usize];
                let bh_ipv4 = space::ipv4_count(bs);
                let loop_ipv4 = space::ipv4_count(ls);
                let (bh_in_ep_ipv4, loop_in_ep_ipv4) = match h_ep {
                    Some(ep) => (
                        if bs.is_false() {
                            0
                        } else {
                            space::ipv4_count(&bs.and(ep))
                        },
                        if ls.is_false() {
                            0
                        } else {
                            space::ipv4_count(&ls.and(ep))
                        },
                    ),
                    None => (0, 0),
                };
                let bh_null_ipv4 = space::ipv4_count(&d.b0_null[s as usize]);
                SrcSummary {
                    src: s,
                    bh_ipv4,
                    loop_ipv4,
                    bh_in_ep_ipv4,
                    loop_in_ep_ipv4,
                    bh_null_ipv4,
                }
            })
            .collect();

        let (mut n_bh, mut n_loop, mut n_both, mut n_bh_ep, mut n_loop_ep) = (0, 0, 0, 0, 0);
        let mut csv = String::from(
            "src,has_blackhole,has_loop,bh_ipv4,loop_ipv4,bh_in_ep_ipv4,loop_in_ep_ipv4,bh_null_ipv4\n",
        );
        for r in &rows {
            let hb = r.bh_ipv4 > 0;
            let hl = r.loop_ipv4 > 0;
            n_bh += hb as usize;
            n_loop += hl as usize;
            n_both += (hb && hl) as usize;
            n_bh_ep += (r.bh_in_ep_ipv4 > 0) as usize;
            n_loop_ep += (r.loop_in_ep_ipv4 > 0) as usize;
            let _ = writeln!(
                csv,
                "{},{},{},{},{},{},{},{}",
                g.names[r.src as usize],
                hb as u8,
                hl as u8,
                r.bh_ipv4,
                r.loop_ipv4,
                r.bh_in_ep_ipv4,
                r.loop_in_ep_ipv4,
                r.bh_null_ipv4
            );
        }
        let path = dir.join("detect.csv");
        write_file(&path, &csv)?;

        let summary_csv = format!(
            "det_ms,t_seed,t_bprop,t_alive,t_scc,t_gfp,t_lprop,n_bseeds,n_bseeds_miss,n_bseeds_null,\
             n_cyclic,n_alive,n_lseeds,max_comp,pops,sources,src_blackhole,src_loop,src_both,\
             src_blackhole_ep,src_loop_ep\n\
             {det_ms:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            d.t[0], d.t[1], d.t[2], d.t[3], d.t[4], d.t[5],
            d.n_bseeds, d.n_bseeds_miss, d.n_bseeds_null,
            d.n_cyclic, d.n_alive, d.n_lseeds, d.max_comp, d.pops,
            rows.len(), n_bh, n_loop, n_both, n_bh_ep, n_loop_ep
        );
        write_file(&dir.join("detect_summary.csv"), &summary_csv)?;

        println!(
            "Stage 2 (S5): sources={} blackhole_srcs={} loop_srcs={} (in_ep: blackhole={} loop={}) \
             bseeds={}(miss={},null={}) cyclic_sccs={} alive_sccs={} lseeds={} -> {}",
            rows.len(),
            n_bh,
            n_loop,
            n_bh_ep,
            n_loop_ep,
            d.n_bseeds,
            d.n_bseeds_miss,
            d.n_bseeds_null,
            d.n_cyclic,
            d.n_alive,
            d.n_lseeds,
            path.display()
        );
        d
    };

    if stages.locate {
        let meter = StageMeter::start();
        let path = dir.join("locate.txt");
        let devices = &network.devices;
        let loc_fn = |v: u32, h: &Bdd| -> Vec<RuleHitSummary> {
            devices
                .get(g.names[v as usize].as_ref())
                .and_then(|dev| dev.encode_state())
                .map(|tbl| locate_rules(tbl, h))
                .unwrap_or_default()
        };
        let loc: Locator = &loc_fn;
        let space_of = |t: u32| -> &Bdd {
            &network.packet_space_by_device[g.names[t as usize].as_ref()]
        };

        // (optional destination, source, kind, stage-1 full reachability, explanation)
        type Record = (Option<u32>, u32, FailKind, Option<bool>, Explained);
        let work = || -> Vec<Record> {
            let mut recs: Vec<Record> = Vec::new();

            // 1) Reachable pairs (when stage 1 is enabled).
            if stages.reach {
                let reach_recs: Vec<Record> = sel
                    .pairs
                    .par_iter()
                    .flat_map_iter(|(&t, srcs)| {
                        let r = reach_space_to(&g, &rix, t, space_of(t));
                        let out: Vec<Record> = srcs
                            .par_iter()
                            .filter_map(|&s| {
                                let full = !unreachable.contains(&(
                                    g.names[s as usize].to_string(),
                                    g.names[t as usize].to_string(),
                                ));
                                explain_reach(&g, &r, s, t, loc)
                                    .map(|e| (Some(t), s, FailKind::Reach, Some(full), e))
                            })
                            .collect();
                        out
                    })
                    .collect();
                recs.extend(reach_recs);
            }

            // 2) Full-space S5 blackhole and loop witnesses per selected source.
            let fail_recs: Vec<Record> = sel
                .detect_srcs
                .par_iter()
                .flat_map_iter(|&s| {
                    let mut out = Vec::new();
                    for kind in [FailKind::Blackhole, FailKind::Loop] {
                        let full_space = match kind {
                            FailKind::Blackhole => &d.b[s as usize],
                            FailKind::Loop => &d.l[s as usize],
                            FailKind::Reach => continue,
                        };
                        if full_space.is_false() {
                            continue;
                        }
                        // Prioritize an endpoint-space witness when one exists; otherwise sample
                        // from the full IPv4 failure space.
                        let ep_sub = h_ep.map(|ep| full_space.and(ep)).filter(|b| !b.is_false());
                        if let Some(e) = explain_failure(&g, &d, s, kind, ep_sub.as_ref(), loc) {
                            out.push((None, s, kind, None, e));
                        }
                    }
                    out
                })
                .collect();
            recs.extend(fail_recs);
            recs
        };

        let mut recs = match opts.locate_threads {
            Some(n) => rayon::ThreadPoolBuilder::new()
                .num_threads(n.max(1))
                .build()
                .map_err(|e| format!("cannot build the locate thread pool: {e}"))?
                .install(work),
            None => work(),
        };
        recs.sort_by_key(|r| (r.2, r.0, r.1));
        let mut text = String::new();
        let mut times = String::from("src,dst,kind,verified,hops,rules,recover_ms,locate_ms\n");
        let mut count: BTreeMap<FailKind, (usize, usize)> = BTreeMap::new();
        let mut rules = 0usize;
        for (t, s, kind, full, e) in &recs {
            let c = count.entry(*kind).or_default();
            c.0 += 1;
            c.1 += e.verified as usize;
            rules += e.rules.hop_rules();
            format_record(&mut text, &g, *s, *t, *full, e);
            let dst_name = t.map_or("*", |tid| g.names[tid as usize].as_ref());
            let _ = writeln!(
                times,
                "{},{},{},{},{},{},{:.4},{:.4}",
                g.names[*s as usize],
                dst_name,
                kind.name(),
                e.verified,
                e.witness.prefix.len() + e.witness.cycle.len() - 1,
                e.rules.hop_rules(),
                e.recover_ms,
                e.locate_ms
            );
        }
        write_file(&path, &text)?;
        // Timings are kept apart so that locate.txt is identical across runs.
        write_file(&dir.join("locate_times.csv"), &times)?;
        let summary: Vec<String> = count
            .iter()
            .map(|(k, (n, v))| format!("{}={} (verified {})", k.name(), n, v))
            .collect();
        println!(
            "Stage 3 (tracing): pairs={} sources={} records={} {} located_rules={} -> {}",
            if stages.reach {
                sel.pairs.values().map(Vec::len).sum::<usize>()
            } else {
                0
            },
            sel.detect_srcs.len(),
            recs.len(),
            summary.join(" "),
            rules,
            path.display()
        );
        meter.finish("Stage 3 (tracing)");
    }
    Ok(())
}

/// One `locate.txt` record: the walk, then the rules of each hop and the terminal.
fn format_record(
    out: &mut String,
    g: &DetectGraph,
    s: u32,
    t: Option<u32>,
    full: Option<bool>,
    e: &Explained,
) {
    let w = &e.witness;
    let mut walk: Vec<(u32, u32)> = w.prefix.clone();
    walk.extend(w.cycle.iter().cloned());
    let hops: Vec<String> = (1..walk.len())
        .map(|i| {
            format!(
                "{}-[{}]->{}",
                g.names[walk[i - 1].0 as usize],
                g.ports[walk[i].1 as usize],
                g.names[walk[i].0 as usize]
            )
        })
        .collect();
    let dst_label = t.map_or("*", |tid| g.names[tid as usize].as_ref());
    let pkt = space::format_ipv4_witness(&w.h).unwrap_or_else(|| "?".to_string());
    let reach_tag = match full {
        Some(true) => " reach=full",
        Some(false) => " reach=partial",
        None => "",
    };
    let _ = writeln!(
        out,
        "{} {} -> {} pkt={pkt}{reach_tag} verified={} prefix={} cycle={} rules={}: {}",
        w.kind.name(),
        g.names[s as usize],
        dst_label,
        e.verified,
        w.prefix.len().saturating_sub(1),
        w.cycle.len(),
        e.rules.hop_rules(),
        hops.join(" | ")
    );
    let rule_lines = |out: &mut String, tag: &str, dev: &str, hits: &[RuleHitSummary]| {
        if hits.is_empty() {
            let _ = writeln!(out, "  {tag} {dev}: (no hit)");
        }
        for h in hits {
            let _ = writeln!(
                out,
                "  {tag} {dev}: {}/{}/{} ports={:?}",
                h.ip, h.prefix_len, h.index, h.ports
            );
        }
    };
    for hop in &e.rules.hops {
        rule_lines(out, "locate", &g.names[hop.state as usize], &hop.hits);
    }
    match &e.rules.terminal {
        Terminal::Delivered => {
            if let Some(tid) = t {
                let _ = writeln!(out, "  delivered at {}", g.names[tid as usize]);
            }
        }
        Terminal::LoopClosed => {
            let entry = w.prefix.last().map_or(s, |x| x.0);
            let _ = writeln!(out, "  loop closed at {}", g.names[entry as usize]);
        }
        Terminal::NoCoverage { state, hits } => {
            let dev = &g.names[*state as usize];
            let _ = writeln!(out, "  blackhole at {dev}: no valid forwarding action");
            rule_lines(out, "match", dev, hits);
        }
        Terminal::ExplicitDrop { state, hits } => {
            let dev = &g.names[*state as usize];
            let _ = writeln!(out, "  blackhole at {dev}: explicit drop (NULL)");
            rule_lines(out, "match", dev, hits);
        }
    }
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    std::fs::File::create(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// `VmRSS` of this process in kB (0 if unavailable).
fn vm_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}

/// User + system CPU time of this process in seconds, from `/proc/self/stat` (clock ticks
/// of 1/100 s, the Linux default).
fn cpu_seconds() -> f64 {
    std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|s| {
            let rest = &s[s.rfind(')')? + 2..];
            let f: Vec<&str> = rest.split_whitespace().collect();
            let utime: f64 = f.get(11)?.parse().ok()?;
            let stime: f64 = f.get(12)?.parse().ok()?;
            Some((utime + stime) / 100.0)
        })
        .unwrap_or(0.0)
}

/// Wall time, CPU time and peak resident memory of one stage: a sampler thread reads `VmRSS` every
/// 2 ms; the delta is the peak minus `VmRSS` when the stage starts.
struct StageMeter {
    start: Instant,
    cpu_start: f64,
    base_kb: u64,
    peak_kb: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    sampler: std::thread::JoinHandle<()>,
}

impl StageMeter {
    fn start() -> Self {
        purge_allocator();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let base_kb = vm_rss_kb();
        let peak_kb = Arc::new(AtomicU64::new(base_kb));
        let stop = Arc::new(AtomicBool::new(false));
        let sampler = {
            let (peak_kb, stop) = (peak_kb.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    peak_kb.fetch_max(vm_rss_kb(), Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            })
        };
        StageMeter {
            start: Instant::now(),
            cpu_start: cpu_seconds(),
            base_kb,
            peak_kb,
            stop,
            sampler,
        }
    }

    fn finish(self, label: &str) {
        let wall_ms = self.start.elapsed().as_secs_f64() * 1000.0;
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.sampler.join();
        let peak = self.peak_kb.load(Ordering::Relaxed).max(vm_rss_kb());
        println!(
            "{label}: wall_ms={wall_ms:.1} cpu_s={:.1} rss_peak_delta_mb={:.1}",
            cpu_seconds() - self.cpu_start,
            peak.saturating_sub(self.base_kb) as f64 / 1024.0
        );
    }
}
