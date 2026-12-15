//! Command line and run loop shared by `pdfs` and `pbfs`: load and encode each dataset as
//! `hetu --detect 1` does, search every edge device over the destination header space
//! (`H_EP`, falling back to full IPv4 if absent) with the same local delivery
//! (`HETU_DELIVERY_FROM_PS`), and write one CSV row per source in the format of `detect.csv`.

use crate::{search_sources, shuffle, Algo};
use clap::Args;
use hetu::config::{CommonArgs, DetectOptions, Tuning};
use hetu::detect::graph::DetectGraph;
use hetu::encode::{encode_dataset, EncodeMode, EncodeOptions};
use hetu::model::dataset::Dataset;
use hetu::model::space;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[derive(Args, Debug)]
pub struct Cli {
    /// Dataset directory or parent of named datasets.
    #[arg(long, env = "DATA_DIR", value_name = "DIR")]
    pub data_dir: PathBuf,
    /// Run one or more named datasets.
    #[arg(long, value_name = "NAME[,NAME...]")]
    pub dataset: Option<String>,
    /// Run `fattree<k>` for each size.
    #[arg(long = "k-list", env = "K_LIST", value_name = "K[,K...]")]
    pub k_list: Option<String>,
    /// Worker threads; each worker searches one source at a time.
    #[arg(long, env = "RAYON_NUM_THREADS", value_name = "N")]
    pub threads: Option<usize>,
    /// Directory of the result files.
    #[arg(long, env = "OUTPUT_DIR", value_name = "DIR", default_value = "results")]
    pub output: PathBuf,
    /// Wall-clock budget for all sources of a dataset, in seconds (0 = unlimited).
    #[arg(long, value_name = "SECONDS", default_value_t = 7200)]
    pub time_limit: u64,
    /// Seed of the random source order.
    #[arg(long, value_name = "N", default_value_t = 1)]
    pub seed: u64,
}

pub fn run(algo: Algo, cli: &Cli) -> ExitCode {
    let program = match algo {
        Algo::Dfs => "pdfs",
        Algo::Bfs => "pbfs",
    };
    let common = CommonArgs {
        data_dir: cli.data_dir.clone(),
        dataset: cli.dataset.clone(),
        k_list: cli.k_list.clone(),
        threads: cli.threads,
        output: cli.output.clone(),
        encode_only: false,
        progress: false,
        reach: false,
        detect: true,
        locate: false,
    };
    let datasets = match common.datasets() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(threads) = cli.threads {
        if let Err(e) = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
        {
            eprintln!("warning: cannot set the thread count: {e}");
        }
    }
    let detect_options = match DetectOptions::from_env() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let tuning = Tuning::from_env();
    println!(
        "{program} | threads={} | time_limit={} s | seed={}",
        rayon::current_num_threads(),
        cli.time_limit,
        cli.seed
    );

    let several = datasets.len() > 1;
    for spec in datasets {
        println!("Running {} ({})", spec.name, spec.dir.display());
        space::init(hetu::runner::IP_BITS);
        let dataset = Dataset::new(&spec.dir.to_string_lossy());
        let options = EncodeOptions {
            mode: EncodeMode::NpBdd,
            full_space: true,
            record_rule_hits: false,
            progress: false,
        };
        let (network, rules) = encode_dataset(&dataset, &options, |rules, route_bytes| {
            hetu::np_bdd::set_table_config(tuning.table_config(route_bytes));
            hetu::np_bdd::configure_bounds(rules, Some(&hetu::np_bdd::DEFAULT_BOUNDS));
        });
        println!("Rules: {rules}");
        let (g, _) = DetectGraph::with_delivery(&network, detect_options.delivery);
        let h = network
            .all_space
            .clone()
            .unwrap_or_else(|| g.bdd_true.clone());
        let mut order: Vec<u32> = network
            .edge_devices
            .iter()
            .filter_map(|n| g.name_id(n))
            .collect();
        order.sort_unstable();
        shuffle(&mut order, cli.seed);

        // Network-model construction and rule loading are not timed.
        let t0 = Instant::now();
        let deadline = (cli.time_limit > 0)
            .then(|| t0.checked_add(Duration::from_secs(cli.time_limit)))
            .flatten();
        let mut results = search_sources(&g, &order, &h, algo, deadline);
        let wall_s = t0.elapsed().as_secs_f64();
        results.sort_unstable_by_key(|r| r.src);

        let ep = network.all_space.as_ref();
        let in_ep = |b: &biodivine_lib_bdd::Bdd| match ep {
            Some(ep) if !b.is_false() => space::ipv4_count(&b.and(ep)),
            _ => 0,
        };
        let mut csv = String::from(
            "src,complete,has_blackhole,has_loop,bh_ipv4,loop_ipv4,bh_in_ep_ipv4,loop_in_ep_ipv4\n",
        );
        let mut complete = 0usize;
        for r in &results {
            complete += r.complete as usize;
            let _ = writeln!(
                csv,
                "{},{},{},{},{},{},{},{}",
                g.names[r.src as usize],
                r.complete as u8,
                !r.blackhole.is_false() as u8,
                !r.looping.is_false() as u8,
                space::ipv4_count(&r.blackhole),
                space::ipv4_count(&r.looping),
                in_ep(&r.blackhole),
                in_ep(&r.looping)
            );
        }
        let dir = if several {
            cli.output.join(&spec.name)
        } else {
            cli.output.clone()
        };
        let path = dir.join(format!("{program}.csv"));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, csv)) {
            eprintln!("error: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        println!(
            "{program}: sources={} complete={} wall_s={:.3} -> {}",
            order.len(),
            complete,
            wall_s,
            path.display()
        );
    }
    println!("Finished");
    ExitCode::SUCCESS
}
