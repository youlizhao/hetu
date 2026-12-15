//! PDFS and PBFS: path-enumeration baselines for blackhole and loop detection.
//!
//! Both baselines search the same forwarding graph as `hetu --detect 1`
//! ([`hetu::detect::graph::DetectGraph`]) over the full IPv4 space and use the same failure
//! definitions:
//!
//! - a packet is delivered where it falls into the local delivery space `T_v`;
//! - a packet is dropped (blackhole) where it is neither forwarded nor delivered, or
//!   matches an explicit `NULL` discard (`Z_v`);
//! - a packet loops when it is forwarded back to a device already on its path.
//!
//! For each source, one thread enumerates every forwarding path with DFS (PDFS) or BFS
//! (PBFS). A search state is `(device, path, packet set)`; the packet set shrinks along
//! the path as it is intersected with the edge predicates. Sources are processed in
//! parallel, in a seeded random order, under one wall-clock budget. A source whose search
//! did not finish before the deadline is reported as incomplete.

pub mod run;

use biodivine_lib_bdd::Bdd;
use hetu::detect::graph::DetectGraph;
use rayon::prelude::*;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// Search order of one source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algo {
    Dfs,
    Bfs,
}

/// The devices on a path, shared between the states that extend it.
struct PathNode {
    parent: Option<Arc<PathNode>>,
    v: u32,
}

impl PathNode {
    fn contains(&self, u: u32) -> bool {
        let mut cur = Some(self);
        while let Some(n) = cur {
            if n.v == u {
                return true;
            }
            cur = n.parent.as_deref();
        }
        false
    }
}

struct State {
    v: u32,
    path: Arc<PathNode>,
    x: Bdd,
}

/// Result of one source.
pub struct SourceResult {
    pub src: u32,
    /// The search finished before the deadline.
    pub complete: bool,
    /// Packets from the source that reach a blackhole on some path (`B_s`).
    pub blackhole: Bdd,
    /// Packets from the source that reach a loop on some path (`L_s`).
    pub looping: Bdd,
}

/// Enumerates every forwarding path of the packets `h` injected at `s`.
pub fn search_source(
    g: &DetectGraph,
    s: u32,
    h: &Bdd,
    algo: Algo,
    deadline: Option<Instant>,
) -> SourceResult {
    let mut blackhole = g.bdd_false.clone();
    let mut looping = g.bdd_false.clone();
    let mut frontier: VecDeque<State> = VecDeque::new();
    if !h.is_false() {
        frontier.push_back(State {
            v: s,
            path: Arc::new(PathNode { parent: None, v: s }),
            x: h.clone(),
        });
    }
    let mut children: Vec<State> = Vec::new();
    let mut expanded = 0usize;
    loop {
        let st = match algo {
            Algo::Dfs => frontier.pop_back(),
            Algo::Bfs => frontier.pop_front(),
        };
        let Some(st) = st else { break };
        expanded += 1;
        // Check the clock every 64 expansions.
        if expanded % 64 == 0 && deadline.is_some_and(|d| Instant::now() >= d) {
            return SourceResult {
                src: s,
                complete: false,
                blackhole,
                looping,
            };
        }
        let vi = st.v as usize;
        let mut drop = st.x.and_not(&g.covered[vi]);
        if !g.z[vi].is_false() {
            drop = drop.or(&st.x.and(&g.z[vi]));
        }
        if !drop.is_false() {
            blackhole = blackhole.or(&drop);
        }
        for e in &g.adj[vi] {
            let y = st.x.and(&e.space);
            if y.is_false() {
                continue;
            }
            if st.path.contains(e.to) {
                looping = looping.or(&y);
            } else {
                children.push(State {
                    v: e.to,
                    path: Arc::new(PathNode {
                        parent: Some(st.path.clone()),
                        v: e.to,
                    }),
                    x: y,
                });
            }
        }
        match algo {
            // Reverse push so that the first edge is explored first.
            Algo::Dfs => {
                while let Some(c) = children.pop() {
                    frontier.push_back(c);
                }
            }
            Algo::Bfs => frontier.extend(children.drain(..)),
        }
    }
    SourceResult {
        src: s,
        complete: true,
        blackhole,
        looping,
    }
}

/// Shuffles `items` with a fixed seed (xorshift64*), so every run uses the same order.
pub fn shuffle(items: &mut [u32], seed: u64) {
    let mut state = seed.max(1);
    let mut next = || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    for i in (1..items.len()).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// Searches every source in `order` on the current rayon pool, one source per worker.
/// Sources not started before `deadline` are skipped and missing from the result.
pub fn search_sources(
    g: &DetectGraph,
    order: &[u32],
    h: &Bdd,
    algo: Algo,
    deadline: Option<Instant>,
) -> Vec<SourceResult> {
    order
        .par_iter()
        .with_max_len(1)
        .filter_map(|&s| {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return None;
            }
            Some(search_source(g, s, h, algo, deadline))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hetu::detect::backward::detect_s5;
    use hetu::model::space;

    /// Packets with the given value of the first header bit (a half of the space).
    fn half(bit_set: bool) -> Bdd {
        space::prefix(if bit_set { "128.0.0.0" } else { "0.0.0.0" }, 1)
    }

    /// PDFS and PBFS must report the same B_s and L_s as Algorithm S5.
    fn check_against_s5(g: &DetectGraph, sources: &[u32]) {
        let rix = g.reverse_index();
        let mut mask = vec![false; g.n()];
        for &s in sources {
            mask[s as usize] = true;
        }
        let d = detect_s5(g, &rix, &mask, false);
        for algo in [Algo::Dfs, Algo::Bfs] {
            for &s in sources {
                let r = search_source(g, s, &g.bdd_true, algo, None);
                assert!(r.complete);
                assert!(r.blackhole == d.b[s as usize], "{algo:?} B_s of {s}");
                assert!(r.looping == d.l[s as usize], "{algo:?} L_s of {s}");
            }
        }
    }

    #[test]
    fn matches_s5_on_blackhole_and_loop() {
        space::init(128);
        let f = space::empty();
        let t = space::full();
        // 0 -> 1 (everything); 1 -> 2 (first half), 1 -> 0 (second half): the second half
        // loops between 0 and 1; 2 delivers the first half locally except a NULL discard.
        let discard = space::prefix("10.0.0.0", 8);
        let deliver = half(false).and_not(&discard);
        let g = DetectGraph::from_parts(
            &["a", "b", "c"],
            &[
                (0, 1, "a->b", t.clone()),
                (1, 2, "b->c", half(false)),
                (1, 0, "b->a", half(true)),
            ],
            vec![f.clone(), f.clone(), deliver],
            vec![f.clone(), f.clone(), discard.clone()],
        );
        check_against_s5(&g, &[0, 1, 2]);
        let r = search_source(&g, 0, &t, Algo::Dfs, None);
        assert!(r.blackhole == discard);
        assert!(r.looping == half(true));
    }

    #[test]
    fn matches_s5_on_ecmp_with_partial_drop() {
        space::init(128);
        let f = space::empty();
        let t = space::full();
        // ECMP 0 -> {1, 2}; 1 delivers everything, 2 delivers only the first half and drops
        // the rest; 3 is a source whose packets have no route at all.
        let g = DetectGraph::from_parts(
            &["s", "x", "y", "z"],
            &[(0, 1, "s->x", t.clone()), (0, 2, "s->y", t.clone())],
            vec![f.clone(), t.clone(), half(false), f.clone()],
            vec![f.clone(), f.clone(), f.clone(), f.clone()],
        );
        check_against_s5(&g, &[0, 3]);
    }

    #[test]
    fn shuffle_is_a_permutation() {
        let mut v: Vec<u32> = (0..100).collect();
        shuffle(&mut v, 7);
        let mut w = v.clone();
        w.sort_unstable();
        assert_eq!(w, (0..100).collect::<Vec<u32>>());
        assert_ne!(v, w);
    }
}
