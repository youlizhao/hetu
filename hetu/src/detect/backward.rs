//! Stage 2: full-header-space blackhole and loop detection (Algorithms S5–S8).
//!
//! Over a header domain `H` (for Algorithm S5, the entire IPv4 space `H = ⊤`):
//! 1. **Algorithm S6 (blackhole seeds)**: for every device `v`, compute the candidate
//!    arrival space `A_v = H` if `v ∈ S` (source edge device) else `⋁_{(u,v)∈E} (H ∧ F(u,v))`.
//!    Local blackhole seeds are `B^0_v = (A_v ∧ ¬Covered_v) ∨ (A_v ∧ Z_v)`, where
//!    `Covered_v = C_v ∨ T_v` includes local delivery (`self->self`) and `Z_v` captures
//!    explicit discard (`NULL`) rules.
//! 2. **Algorithm S8 (backward propagation)**: multi-seed delta worklist over `G` computes
//!    `B_v`, the headers that can reach a blackhole from `v`.
//! 3. **Algorithm S7 (cyclic SCCs & loop GFP)**: iterative Tarjan SCC over live edges
//!    finds every cyclic component `C`; inside each `C`, greatest fixed point
//!    `K_v ← K_v ∧ ⋁_{(v,w)∈C} (F(v,w) ∧ K_w)` starting from `K^(0) = H` leaves `K*_v`,
//!    the headers that can circulate forever.
//! 4. **Algorithm S8 (loop propagation)**: backward delta propagation from all `K*` seeds
//!    computes `L_v`, the headers that can reach a packet-compatible loop from `v`.

use crate::model::space;
use crate::detect::graph::DetectGraph;
use biodivine_lib_bdd::Bdd;
use std::collections::VecDeque;
use std::time::Instant;

/// Result of full-space (or domain-scoped) backward failure detection (Algorithms S5–S8).
pub struct FullSpaceDetect {
    /// `B_v`: headers in `H` that can reach a blackhole from `v`.
    pub b: Vec<Bdd>,
    /// `B^0_v`: local blackhole seeds `A_v ∧ ((H \ Covered_v) ∨ Z_v)`.
    pub b0: Vec<Bdd>,
    /// `B^{0,null}_v`: local explicit-discard (`NULL`) blackhole seeds `A_v ∧ Z_v`.
    pub b0_null: Vec<Bdd>,
    /// `L_v`: headers in `H` that can reach a packet-compatible loop from `v`.
    pub l: Vec<Bdd>,
    /// `K*_v`: surviving loop spaces across all cyclic SCCs.
    pub kstar: Vec<Bdd>,
    pub n_bseeds: usize,
    pub n_bseeds_miss: usize,
    pub n_bseeds_null: usize,
    pub n_cyclic: usize,
    pub n_alive: usize,
    pub n_lseeds: usize,
    pub max_comp: usize,
    /// Stage breakdown in ms: `[bseeds, bprop, alive, scc, gfp, lprop]`.
    pub t: [f64; 6],
    pub pops: usize,
}

/// Algorithm S5: single-pass backward blackhole and loop detection over the full IPv4
/// header space (`H = ⊤`).
///
/// Set `stop_at_src = false` on device-level graphs where edge devices may carry transit
/// traffic; set `stop_at_src = true` only when sources are strictly non-transit endpoints.
pub fn detect_s5(
    g: &DetectGraph,
    rix: &[Vec<(u32, u32)>],
    src_mask: &[bool],
    stop_at_src: bool,
) -> FullSpaceDetect {
    detect_domain(g, rix, src_mask, &g.bdd_true, stop_at_src)
}

/// Unified domain-scoped backward failure detection (Algorithms S6–S8) over `domain_h`.
/// Pass `domain_h = &g.bdd_true` for Algorithm S5 (full IPv4 header space).
pub fn detect_domain(
    g: &DetectGraph,
    rix: &[Vec<(u32, u32)>],
    src_mask: &[bool],
    domain_h: &Bdd,
    stop_at_src: bool,
) -> FullSpaceDetect {
    let n = g.n();
    let mut tt = [0.0f64; 6];
    let mut tp = Instant::now();
    let lap = |tp: &mut Instant| {
        let x = tp.elapsed().as_secs_f64() * 1000.0;
        *tp = Instant::now();
        x
    };

    let is_full = domain_h.is_true();
    let total_edges = g.edge_count();
    let mut alive = vec![false; total_edges];

    // When restricted to a sub-domain H ⊂ ⊤, precompute P(u,v) = H ∧ F(u,v) once per edge.
    let p_edges: Option<Vec<Option<Bdd>>> = if !is_full && !domain_h.is_false() {
        let mut pe: Vec<Option<Bdd>> = vec![None; total_edges];
        for es in &g.adj {
            for e in es {
                if e.space.is_false() {
                    continue;
                }
                let restricted = e.space.and(domain_h);
                if !restricted.is_false() {
                    alive[e.eid as usize] = true;
                    pe[e.eid as usize] = Some(restricted);
                }
            }
        }
        Some(pe)
    } else {
        if !domain_h.is_false() {
            for es in &g.adj {
                for e in es {
                    alive[e.eid as usize] = !e.space.is_false();
                }
            }
        }
        None
    };
    let pe_ref = p_edges.as_deref();
    tt[2] = lap(&mut tp);

    // Algorithm S6: local blackhole seeds B^0_v = A_v ∧ ((H \ Covered_v) ∨ Z_v).
    let mut b0: Vec<Bdd> = vec![g.bdd_false.clone(); n];
    let mut b0_null: Vec<Bdd> = vec![g.bdd_false.clone(); n];
    let mut bseeds: Vec<(u32, Bdd)> = Vec::new();
    let mut n_bseeds_miss = 0usize;
    let mut n_bseeds_null = 0usize;

    if !domain_h.is_false() {
        for v in 0..n {
            let av = if src_mask[v] {
                domain_h.clone()
            } else {
                let mut incoming: Vec<Bdd> = Vec::with_capacity(rix[v].len());
                for &(u, p) in &rix[v] {
                    let e = &g.adj[u as usize][p as usize];
                    match pe_ref {
                        Some(pe) => {
                            if let Some(b) = &pe[e.eid as usize] {
                                incoming.push(b.clone());
                            }
                        }
                        None => {
                            if !e.space.is_false() {
                                incoming.push(e.space.clone());
                            }
                        }
                    }
                }
                space::tree_or(incoming, &g.bdd_false)
            };
            if av.is_false() {
                continue;
            }
            let b_miss = av.and_not(&g.covered[v]);
            let b_null = if g.z[v].is_false() {
                g.bdd_false.clone()
            } else {
                av.and(&g.z[v])
            };
            if !b_miss.is_false() {
                n_bseeds_miss += 1;
            }
            if !b_null.is_false() {
                n_bseeds_null += 1;
                b0_null[v] = b_null.clone();
            }
            let b = if b_null.is_false() {
                b_miss
            } else if b_miss.is_false() {
                b_null
            } else {
                b_miss.or(&b_null)
            };
            if !b.is_false() {
                b0[v] = b.clone();
                bseeds.push((v as u32, b));
            }
        }
    }
    tt[0] = lap(&mut tp);
    let n_bseeds = bseeds.len();

    // Algorithm S8 (blackhole propagation): B <- BACKWARD_TO_ENDPOINTS(G, S, B^0).
    let (b, mut pops) = if bseeds.is_empty() {
        (vec![g.bdd_false.clone(); n], 0)
    } else {
        backward_propagate(g, rix, src_mask, &bseeds, stop_at_src, pe_ref)
    };
    tt[1] = lap(&mut tp);

    // Algorithm S7: cyclic SCCs and greatest fixed point per component.
    let comps = cyclic_sccs(g, &alive);
    tt[3] = lap(&mut tp);

    let mut kstar: Vec<Bdd> = vec![g.bdd_false.clone(); n];
    let mut kseeds: Vec<(u32, Bdd)> = Vec::new();
    let mut n_alive = 0usize;
    let mut pos = vec![u32::MAX; n];
    for comp in &comps {
        let k = loop_gfp(g, comp, domain_h, &alive, pe_ref, &mut pos);
        let mut any = false;
        for (&v, kb) in comp.iter().zip(k.into_iter()) {
            if !kb.is_false() {
                kstar[v as usize] = kb.clone();
                kseeds.push((v, kb));
                any = true;
            }
        }
        if any {
            n_alive += 1;
        }
    }
    tt[4] = lap(&mut tp);

    // Algorithm S8 (loop propagation): L <- BACKWARD_TO_ENDPOINTS(G, S, K*).
    let l = if kseeds.is_empty() {
        vec![g.bdd_false.clone(); n]
    } else {
        let (seen_l, lpops) = backward_propagate(g, rix, src_mask, &kseeds, stop_at_src, pe_ref);
        pops += lpops;
        seen_l
    };
    tt[5] = lap(&mut tp);

    FullSpaceDetect {
        b,
        b0,
        b0_null,
        l,
        kstar,
        n_bseeds,
        n_bseeds_miss,
        n_bseeds_null,
        n_cyclic: comps.len(),
        n_alive,
        n_lseeds: kseeds.len(),
        max_comp: comps.iter().map(|c| c.len()).max().unwrap_or(0),
        t: tt,
        pops,
    }
}

/// Algorithm S8: multi-seed backward delta propagation over `G`. Each worklist node carries
/// only the newly discovered header delta `Δ` not yet propagated to its predecessors.
pub fn backward_propagate(
    g: &DetectGraph,
    rix: &[Vec<(u32, u32)>],
    src_mask: &[bool],
    seeds: &[(u32, Bdd)],
    stop_at_src: bool,
    p_edges: Option<&[Option<Bdd>]>,
) -> (Vec<Bdd>, usize) {
    let n = g.n();
    let mut seen: Vec<Bdd> = vec![g.bdd_false.clone(); n];
    let mut pending: Vec<Option<Bdd>> = (0..n).map(|_| None).collect();
    let mut inq = vec![false; n];
    let mut queue: VecDeque<u32> = VecDeque::new();
    for (v, b) in seeds {
        let vi = *v as usize;
        if b.is_false() {
            continue;
        }
        seen[vi] = seen[vi].or(b);
        if stop_at_src && src_mask[vi] {
            continue;
        }
        pending[vi] = Some(match pending[vi].take() {
            Some(p) => p.or(b),
            None => b.clone(),
        });
        if !inq[vi] {
            inq[vi] = true;
            queue.push_back(*v);
        }
    }
    let mut pops = 0usize;
    while let Some(w) = queue.pop_front() {
        pops += 1;
        inq[w as usize] = false;
        let Some(delta) = pending[w as usize].take() else {
            continue;
        };
        for &(u, p) in &rix[w as usize] {
            let e = &g.adj[u as usize][p as usize];
            let edge_bdd: &Bdd = match p_edges {
                Some(pe) => match &pe[e.eid as usize] {
                    Some(b) => b,
                    None => continue,
                },
                None => {
                    if e.space.is_false() {
                        continue;
                    }
                    &e.space
                }
            };
            let y = edge_bdd.and(&delta);
            if y.is_false() {
                continue;
            }
            let ui = u as usize;
            let new = y.and_not(&seen[ui]);
            if new.is_false() {
                continue;
            }
            seen[ui] = seen[ui].or(&new);
            if stop_at_src && src_mask[ui] {
                continue;
            }
            pending[ui] = Some(match pending[ui].take() {
                Some(q) => q.or(&new),
                None => new,
            });
            if !inq[ui] {
                inq[ui] = true;
                queue.push_back(u);
            }
        }
    }
    (seen, pops)
}

/// Iterative Tarjan SCC on `G` restricted to `alive` edges. Returns only cyclic components
/// (`|C| > 1` or a singleton with an alive self-loop), each sorted by node id.
fn cyclic_sccs(g: &DetectGraph, alive: &[bool]) -> Vec<Vec<u32>> {
    let n = g.n();
    let mut index = vec![u32::MAX; n];
    let mut low = vec![0u32; n];
    let mut on = vec![false; n];
    let mut stack: Vec<u32> = Vec::new();
    let mut next = 0u32;
    let mut out: Vec<Vec<u32>> = Vec::new();
    for root in 0..n as u32 {
        if index[root as usize] != u32::MAX {
            continue;
        }
        let mut call: Vec<(u32, usize)> = vec![(root, 0)];
        index[root as usize] = next;
        low[root as usize] = next;
        next += 1;
        stack.push(root);
        on[root as usize] = true;
        while let Some(&(v, pos)) = call.last() {
            let es = &g.adj[v as usize];
            if pos < es.len() {
                call.last_mut().expect("top").1 += 1;
                let e = &es[pos];
                if !alive[e.eid as usize] {
                    continue;
                }
                let w = e.to;
                if index[w as usize] == u32::MAX {
                    index[w as usize] = next;
                    low[w as usize] = next;
                    next += 1;
                    stack.push(w);
                    on[w as usize] = true;
                    call.push((w, 0));
                } else if on[w as usize] {
                    low[v as usize] = low[v as usize].min(index[w as usize]);
                }
            } else {
                call.pop();
                if let Some(&(p, _)) = call.last() {
                    low[p as usize] = low[p as usize].min(low[v as usize]);
                }
                if low[v as usize] == index[v as usize] {
                    let mut comp = Vec::new();
                    while let Some(w) = stack.pop() {
                        on[w as usize] = false;
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    let cyclic = comp.len() > 1
                        || g.adj[v as usize]
                            .iter()
                            .any(|e| e.to == v && alive[e.eid as usize]);
                    if cyclic {
                        comp.sort_unstable();
                        out.push(comp);
                    }
                }
            }
        }
    }
    out
}

/// Algorithm S7: loop greatest fixed point inside one cyclic SCC `comp`, starting from
/// `K^(0) = domain_h` and iterating `K_v' = K_v ∧ ⋁_{(v,w)∈C} (F(v,w) ∧ K_w)`.
fn loop_gfp(
    g: &DetectGraph,
    comp: &[u32],
    domain_h: &Bdd,
    alive: &[bool],
    p_edges: Option<&[Option<Bdd>]>,
    pos: &mut [u32],
) -> Vec<Bdd> {
    for (i, &v) in comp.iter().enumerate() {
        pos[v as usize] = i as u32;
    }
    let mut k: Vec<Bdd> = vec![domain_h.clone(); comp.len()];
    loop {
        let mut next: Vec<Bdd> = Vec::with_capacity(comp.len());
        let mut changed = false;
        let mut any_nonempty = false;
        for (i, &v) in comp.iter().enumerate() {
            if k[i].is_false() {
                next.push(k[i].clone());
                continue;
            }
            let mut acc = g.bdd_false.clone();
            for e in &g.adj[v as usize] {
                if !alive[e.eid as usize] {
                    continue;
                }
                let j = pos[e.to as usize];
                if j == u32::MAX {
                    continue;
                }
                let kj = &k[j as usize];
                if kj.is_false() {
                    continue;
                }
                let edge_bdd: &Bdd = match p_edges {
                    Some(pe) => match &pe[e.eid as usize] {
                        Some(b) => b,
                        None => continue,
                    },
                    None => &e.space,
                };
                let step = edge_bdd.and(kj);
                if !step.is_false() {
                    acc = acc.or(&step);
                }
            }
            let nv = k[i].and(&acc);
            if nv != k[i] {
                changed = true;
            }
            if !nv.is_false() {
                any_nonempty = true;
            }
            next.push(nv);
        }
        if !changed || !any_nonempty {
            for &v in comp {
                pos[v as usize] = u32::MAX;
            }
            return next;
        }
        k = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locate::{explain_failure, FailKind, Terminal};

    fn init_space() {
        space::init(128);
    }

    #[test]
    fn s5_local_delivery_terminates_without_false_blackhole() {
        init_space();
        let p_dst = space::prefix("10.0.1.0", 24);
        let p_src = space::prefix("10.0.0.0", 24);
        let empty = space::empty();
        // s (0) forwards 10.0.1.0/24 -> d (1); d delivers 10.0.1.0/24 locally via T_d.
        let g = DetectGraph::from_parts(
            &["s", "d"],
            &[(0, 1, "s->d", p_dst.clone()), (1, 0, "d->s", p_src.clone())],
            vec![p_src.clone(), p_dst.clone()],
            vec![empty.clone(), empty.clone()],
        );
        let rix = g.reverse_index();
        let src_mask = vec![true, true];
        let d = detect_s5(&g, &rix, &src_mask, false);

        // Inside 10.0.1.0/24, s has neither blackhole nor loop.
        assert!(d.b[0].and(&p_dst).is_false());
        assert!(d.l[0].is_false());
        // Outside 10.0.0.0/24 ∪ 10.0.1.0/24, full-space S5 reports a blackhole at s.
        let outside = space::prefix("192.168.1.0", 24);
        assert_eq!(d.b[0].and(&outside), outside);
    }

    #[test]
    fn s5_explicit_null_blackhole_and_witness() {
        init_space();
        let p_null = space::prefix("10.1.0.0", 24);
        let empty = space::empty();
        // s (0) forwards 10.1.0.0/24 to r (1); r has an explicit NULL discard for 10.1.0.0/24.
        let g = DetectGraph::from_parts(
            &["s", "r"],
            &[(0, 1, "s->r", p_null.clone())],
            vec![empty.clone(), empty.clone()],
            vec![empty.clone(), p_null.clone()],
        );
        let rix = g.reverse_index();
        let src_mask = vec![true, false];
        let d = detect_s5(&g, &rix, &src_mask, false);

        assert_eq!(d.b0_null[1], p_null);
        assert_eq!(d.b[0].and(&p_null), p_null);
        assert_eq!(d.n_bseeds_null, 1);

        let no_loc = |_: u32, _: &Bdd| Vec::new();
        let exp = explain_failure(&g, &d, 0, FailKind::Blackhole, Some(&p_null), &no_loc)
            .expect("should explain NULL blackhole");
        assert!(exp.verified);
        assert!(matches!(
            exp.rules.terminal,
            Terminal::ExplicitDrop { state: 1, .. }
        ));
    }

    #[test]
    fn s5_packet_incompatible_cycle_eliminated_by_gfp() {
        init_space();
        let p1 = space::prefix("10.0.1.0", 24);
        let p2 = space::prefix("10.0.2.0", 24);
        let empty = space::empty();
        // Structural cycle 0 <-> 1, but edge labels are disjoint (p1 vs p2).
        let g = DetectGraph::from_parts(
            &["a", "b"],
            &[(0, 1, "a->b", p1.clone()), (1, 0, "b->a", p2.clone())],
            vec![p2, p1],
            vec![empty.clone(), empty.clone()],
        );
        let rix = g.reverse_index();
        let src_mask = vec![true, true];
        let d = detect_s5(&g, &rix, &src_mask, false);

        assert_eq!(d.n_cyclic, 1);
        assert_eq!(d.n_alive, 0);
        assert!(d.l[0].is_false());
        assert!(d.l[1].is_false());
    }

    #[test]
    fn s5_full_space_loop_and_verified_witness() {
        init_space();
        let p_loop = space::prefix("172.16.5.0", 24);
        let empty = space::empty();
        // s (0) -> r1 (1) <-> r2 (2) all forwarding 172.16.5.0/24.
        let g = DetectGraph::from_parts(
            &["s", "r1", "r2"],
            &[
                (0, 1, "s->r1", p_loop.clone()),
                (1, 2, "r1->r2", p_loop.clone()),
                (2, 1, "r2->r1", p_loop.clone()),
            ],
            vec![empty.clone(), empty.clone(), empty.clone()],
            vec![empty.clone(), empty.clone(), empty.clone()],
        );
        let rix = g.reverse_index();
        let src_mask = vec![true, false, false];
        let d = detect_s5(&g, &rix, &src_mask, false);

        assert_eq!(d.n_alive, 1);
        assert_eq!(d.kstar[1], p_loop);
        assert_eq!(d.kstar[2], p_loop);
        assert_eq!(d.l[0], p_loop);

        let no_loc = |_: u32, _: &Bdd| Vec::new();
        let exp = explain_failure(&g, &d, 0, FailKind::Loop, None, &no_loc)
            .expect("should explain loop");
        assert!(exp.verified);
        assert_eq!(exp.witness.cycle.len(), 2);
        assert!(matches!(exp.rules.terminal, Terminal::LoopClosed));
    }

    #[test]
    fn s5_transit_edge_device_propagates_when_stop_at_src_false() {
        init_space();
        let p = space::prefix("10.9.0.0", 24);
        let empty = space::empty();
        // e0 (src) -> e1 (src) -> r (blackhole)
        let g = DetectGraph::from_parts(
            &["e0", "e1", "r"],
            &[(0, 1, "e0->e1", p.clone()), (1, 2, "e1->r", p.clone())],
            vec![empty.clone(), empty.clone(), empty.clone()],
            vec![empty.clone(), empty.clone(), p.clone()],
        );
        let rix = g.reverse_index();
        let src_mask = vec![true, true, false];

        let d_full = detect_s5(&g, &rix, &src_mask, false);
        assert_eq!(d_full.b[0].and(&p), p);

        let d_stop = detect_s5(&g, &rix, &src_mask, true);
        // When stopping at edge e1, the downstream blackhole at r does not propagate past e1 to e0.
        assert!(d_stop.b[0].and(&p).is_false());
        assert_eq!(d_stop.b[1].and(&p), p);
    }
}
