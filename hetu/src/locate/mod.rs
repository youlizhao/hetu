//! Stage 3: path tracing and rule localization, guided by the backward-propagated spaces of
//! stages 1 and 2.
//!
//! - `R_s` (reachability, [`reach_space_to`]): headers delivered at destination `t`;
//! - `B_s` / `L_s` (stage 2 Algorithm S5, [`crate::detect::backward::FullSpaceDetect`]):
//!   headers over the full IPv4 space that reach a blackhole or a forwarding loop.
//!
//! To explain one outcome, one concrete packet `h` is sampled from the source-side space,
//! a concrete walk is recovered by BFS from the source over edges that accept `h` and only
//! through nodes whose propagated space still accepts `h`, and the FIB rules matched on
//! every hop are located with [`rule_locate::locate_rules`]. An independent checker
//! ([`verify_witness`] / [`verify_witness_failure`]) replays the walk on the graph alone.

pub mod rule_locate;

use crate::detect::backward::FullSpaceDetect;
use crate::detect::graph::{DetectEdge, DetectGraph};
use biodivine_lib_bdd::Bdd;
use rule_locate::RuleHitSummary;
use std::collections::VecDeque;
use std::time::Instant;

/// What a witness shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FailKind {
    /// `h` is delivered at the destination.
    Reach,
    /// `h` is dropped: no valid forwarding action covers it, or an explicit `NULL` rule matches it.
    Blackhole,
    /// `h` circulates forever.
    Loop,
}

impl FailKind {
    pub fn name(self) -> &'static str {
        match self {
            FailKind::Reach => "REACH",
            FailKind::Blackhole => "BLACKHOLE",
            FailKind::Loop => "LOOP",
        }
    }
}

/// A concrete walk of one packet.
#[derive(Clone)]
pub struct Witness {
    pub kind: FailKind,
    /// The packet: one satisfying valuation of the source-side space, as a cube.
    pub h: Bdd,
    /// `(node, edge used to enter it)` from the source; the source has eid `u32::MAX`.
    /// For `Reach` the last node is the destination.
    pub prefix: Vec<(u32, u32)>,
    /// Loop only: nodes after the cycle entry, each with the edge entering it. The last
    /// element is the entry node itself, reached through the closing edge.
    pub cycle: Vec<(u32, u32)>,
    /// Cardinality of the source-side space the packet was sampled from.
    pub x_card: f64,
}

/// The rules one forwarding hop uses for `h`.
#[derive(Clone)]
pub struct HopRules {
    pub state: u32,
    pub eid: u32,
    pub hits: Vec<RuleHitSummary>,
}

/// How the walk ends.
#[derive(Clone)]
pub enum Terminal {
    /// Delivered at the destination.
    Delivered,
    /// No valid forwarding action covers `h` at `state`. `hits` lists rules that match `h`
    /// but whose next hops are unusable (empty = no rule matches at all).
    NoCoverage { state: u32, hits: Vec<RuleHitSummary> },
    /// An explicit drop action (`Z_v`) matches `h`.
    ExplicitDrop { state: u32, hits: Vec<RuleHitSummary> },
    LoopClosed,
}

/// Located rules of a witness.
#[derive(Clone)]
pub struct RuleEvidence {
    pub hops: Vec<HopRules>,
    pub terminal: Terminal,
}

impl RuleEvidence {
    /// Rules located on the forwarding hops (terminal evidence not counted).
    pub fn hop_rules(&self) -> usize {
        self.hops.iter().map(|h| h.hits.len()).sum()
    }
}

/// One explained witness with located rules and independent verification status.
pub struct Explained {
    pub witness: Witness,
    pub rules: RuleEvidence,
    pub verified: bool,
    /// Sampling, walk recovery and verification, ms.
    pub recover_ms: f64,
    /// Rule localization over the whole walk, ms.
    pub locate_ms: f64,
}

/// Rule localization callback: `(node, packet) -> rules of that node that match it`.
pub type Locator<'a> = &'a (dyn Fn(u32, &Bdd) -> Vec<RuleHitSummary> + Sync);

/// One concrete packet from `x` (`x` must already be the source-side space).
pub fn sample_packet(x: &Bdd) -> Option<Bdd> {
    x.sat_witness().map(Bdd::from)
}

pub(crate) fn edge_of(g: &DetectGraph, from: u32, eid: u32) -> Option<&DetectEdge> {
    g.adj[from as usize].iter().find(|e| e.eid == eid)
}

/// `h ⊆ space`.
#[inline]
pub(crate) fn accepts(h: &Bdd, space: &Bdd) -> bool {
    h.and_not(space).is_false()
}

/// Independent checker for a destination-scoped witness (`s -> t`).
pub fn verify_witness(g: &DetectGraph, s: u32, t: u32, w: &Witness) -> bool {
    if w.h.is_false() || w.prefix.is_empty() || w.prefix[0].0 != s || s == t {
        return false;
    }
    let mut cur = s;
    let last = w.prefix.len() - 1;
    for (i, &(st, eid)) in w.prefix.iter().enumerate().skip(1) {
        let Some(e) = edge_of(g, cur, eid) else {
            return false;
        };
        let may_be_t = w.kind == FailKind::Reach && i == last;
        if e.to != st || (st == t && !may_be_t) || !accepts(&w.h, &e.space) {
            return false;
        }
        cur = st;
    }
    match w.kind {
        FailKind::Reach => w.cycle.is_empty() && cur == t,
        FailKind::Blackhole => {
            let v = cur as usize;
            w.cycle.is_empty()
                && (w.h.and(&g.covered[v]).is_false() || !w.h.and(&g.z[v]).is_false())
        }
        FailKind::Loop => {
            if w.cycle.is_empty() {
                return false;
            }
            let entry = cur;
            for &(st, eid) in &w.cycle {
                let Some(e) = edge_of(g, cur, eid) else {
                    return false;
                };
                if e.to != st || st == t || !accepts(&w.h, &e.space) {
                    return false;
                }
                cur = st;
            }
            cur == entry
        }
    }
}

/// Independent checker for a full-space S5 failure witness (blackhole or loop from `s`,
/// with no fixed destination `t`).
pub fn verify_witness_failure(g: &DetectGraph, s: u32, w: &Witness) -> bool {
    if w.kind == FailKind::Reach || w.h.is_false() || w.prefix.is_empty() || w.prefix[0].0 != s {
        return false;
    }
    let mut cur = s;
    for &(st, eid) in w.prefix.iter().skip(1) {
        let Some(e) = edge_of(g, cur, eid) else {
            return false;
        };
        if e.to != st || !accepts(&w.h, &e.space) {
            return false;
        }
        cur = st;
    }
    match w.kind {
        FailKind::Reach => false,
        FailKind::Blackhole => {
            let v = cur as usize;
            w.cycle.is_empty()
                && (w.h.and(&g.covered[v]).is_false() || !w.h.and(&g.z[v]).is_false())
        }
        FailKind::Loop => {
            if w.cycle.is_empty() {
                return false;
            }
            let entry = cur;
            for &(st, eid) in &w.cycle {
                let Some(e) = edge_of(g, cur, eid) else {
                    return false;
                };
                if e.to != st || !accepts(&w.h, &e.space) {
                    return false;
                }
                cur = st;
            }
            cur == entry
        }
    }
}

/// Rules of every forwarding hop of `w`, plus the terminal evidence.
pub fn localize_rules(g: &DetectGraph, w: &Witness, loc: Locator) -> RuleEvidence {
    let mut walk: Vec<(u32, u32)> = w.prefix.clone();
    walk.extend(w.cycle.iter().cloned());
    let mut hops = Vec::with_capacity(walk.len());
    for i in 1..walk.len() {
        let from = walk[i - 1].0;
        hops.push(HopRules {
            state: from,
            eid: walk[i].1,
            hits: loc(from, &w.h),
        });
    }
    let terminal = match w.kind {
        FailKind::Reach => Terminal::Delivered,
        FailKind::Loop => Terminal::LoopClosed,
        FailKind::Blackhole => {
            let v = w.prefix.last().map(|x| x.0).unwrap_or(0);
            let hits = loc(v, &w.h);
            if !w.h.and(&g.z[v as usize]).is_false() {
                Terminal::ExplicitDrop { state: v, hits }
            } else {
                Terminal::NoCoverage { state: v, hits }
            }
        }
    };
    RuleEvidence { hops, terminal }
}

/// BFS from `s` over graph edges that accept `h`, entering only nodes with `allow`, to the
/// first node satisfying `goal`.
fn h_bfs(
    g: &DetectGraph,
    s: u32,
    h: &Bdd,
    allow: impl Fn(u32) -> bool,
    goal: impl Fn(u32) -> bool,
) -> Option<Vec<(u32, u32)>> {
    let n = g.n();
    let mut parent: Vec<(u32, u32)> = vec![(u32::MAX, u32::MAX); n];
    let mut seen = vec![false; n];
    let mut q = VecDeque::new();
    seen[s as usize] = true;
    q.push_back(s);
    let mut hit = None;
    while let Some(v) = q.pop_front() {
        if goal(v) {
            hit = Some(v);
            break;
        }
        for e in &g.adj[v as usize] {
            if seen[e.to as usize] || !allow(e.to) || !accepts(h, &e.space) {
                continue;
            }
            seen[e.to as usize] = true;
            parent[e.to as usize] = (v, e.eid);
            q.push_back(e.to);
        }
    }
    Some(walk_back(&parent, s, hit?))
}

/// The `(node, eid)` sequence from `s` to `end` along BFS parents.
pub(crate) fn walk_back(parent: &[(u32, u32)], s: u32, end: u32) -> Vec<(u32, u32)> {
    let mut seq = Vec::new();
    let mut cur = end;
    while cur != s {
        let (p, eid) = parent[cur as usize];
        seq.push((cur, eid));
        cur = p;
    }
    seq.push((s, u32::MAX));
    seq.reverse();
    seq
}

/// Explains a full-space S5 blackhole or loop for source `s`. If `sample_from` is `Some`,
/// samples the witness packet from that subset of `B_s` / `L_s` (e.g. `B_s ∧ H_EP`).
pub fn explain_failure(
    g: &DetectGraph,
    d: &FullSpaceDetect,
    s: u32,
    kind: FailKind,
    sample_from: Option<&Bdd>,
    loc: Locator,
) -> Option<Explained> {
    if kind == FailKind::Reach {
        return None;
    }
    let full_x = match kind {
        FailKind::Blackhole => &d.b[s as usize],
        FailKind::Loop => &d.l[s as usize],
        FailKind::Reach => return None,
    };
    let x = sample_from.unwrap_or(full_x);
    if x.is_false() {
        return None;
    }
    let t0 = Instant::now();
    let h = sample_packet(x)?;
    let n = g.n();
    let mut witness = match kind {
        FailKind::Blackhole => {
            let prefix = h_bfs(
                g,
                s,
                &h,
                |v| accepts(&h, &d.b[v as usize]),
                |v| !d.b0[v as usize].is_false() && accepts(&h, &d.b0[v as usize]),
            )?;
            Witness {
                kind: FailKind::Blackhole,
                h: h.clone(),
                prefix,
                cycle: Vec::new(),
                x_card: 0.0,
            }
        }
        FailKind::Loop => {
            let in_k = |v: u32| !d.kstar[v as usize].is_false() && accepts(&h, &d.kstar[v as usize]);
            let mut walk = h_bfs(g, s, &h, |v| accepts(&h, &d.l[v as usize]), in_k)?;
            let mut guard = 0usize;
            loop {
                let cur = walk.last()?.0;
                let e = g.adj[cur as usize]
                    .iter()
                    .find(|e| in_k(e.to) && accepts(&h, &e.space))?;
                if let Some(pos) = walk.iter().position(|x| x.0 == e.to) {
                    let prefix = walk[..=pos].to_vec();
                    let mut cycle: Vec<(u32, u32)> = walk[pos + 1..].to_vec();
                    cycle.push((e.to, e.eid));
                    break Witness {
                        kind: FailKind::Loop,
                        h: h.clone(),
                        prefix,
                        cycle,
                        x_card: 0.0,
                    };
                }
                walk.push((e.to, e.eid));
                guard += 1;
                if guard > n + 1 {
                    return None;
                }
            }
        }
        FailKind::Reach => return None,
    };
    witness.x_card = x.cardinality();
    let verified = verify_witness_failure(g, s, &witness);
    let recover_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let rules = localize_rules(g, &witness, loc);
    let locate_ms = t1.elapsed().as_secs_f64() * 1000.0;
    Some(Explained {
        witness,
        rules,
        verified,
        recover_ms,
        locate_ms,
    })
}

/// `R_v`: headers of `h` that can reach `t` from `v` (packets are delivered at `t` and not
/// forwarded further). Backward fixed point, the same propagation as reachability
/// verification.
pub fn reach_space_to(g: &DetectGraph, rix: &[Vec<(u32, u32)>], t: u32, h: &Bdd) -> Vec<Bdd> {
    let n = g.n();
    let mut r: Vec<Bdd> = vec![g.bdd_false.clone(); n];
    let mut inq = vec![false; n];
    let mut q = VecDeque::new();
    r[t as usize] = h.clone();
    inq[t as usize] = true;
    q.push_back(t);
    while let Some(w) = q.pop_front() {
        inq[w as usize] = false;
        for &(u, p) in &rix[w as usize] {
            if u == t {
                continue;
            }
            let e = &g.adj[u as usize][p as usize];
            let y = e.space.and(&r[w as usize]);
            let new = y.and_not(&r[u as usize]);
            if new.is_false() {
                continue;
            }
            r[u as usize] = r[u as usize].or(&new);
            if !inq[u as usize] {
                inq[u as usize] = true;
                q.push_back(u);
            }
        }
    }
    r
}

/// EXPLAIN_REACH: one delivered path of `s` toward `t`, guided by `R`. BFS from `s` over
/// edges that accept `h`, only through nodes whose `R` accepts `h`, until `t` is reached;
/// `t` is a goal and is never expanded. `None` if `s` reaches nothing of `t`.
pub fn explain_reach(
    g: &DetectGraph,
    r: &[Bdd],
    s: u32,
    t: u32,
    loc: Locator,
) -> Option<Explained> {
    let x = &r[s as usize];
    if x.is_false() || s == t {
        return None;
    }
    let t0 = Instant::now();
    let h = sample_packet(x)?;
    let n = g.n();
    let mut parent: Vec<(u32, u32)> = vec![(u32::MAX, u32::MAX); n];
    let mut seen = vec![false; n];
    let mut q = VecDeque::new();
    seen[s as usize] = true;
    q.push_back(s);
    let mut found = false;
    'bfs: while let Some(v) = q.pop_front() {
        for e in &g.adj[v as usize] {
            let w = e.to as usize;
            if seen[w] || !accepts(&h, &e.space) || !accepts(&h, &r[w]) {
                continue;
            }
            seen[w] = true;
            parent[w] = (v, e.eid);
            if e.to == t {
                found = true;
                break 'bfs;
            }
            q.push_back(e.to);
        }
    }
    if !found {
        return None;
    }
    let witness = Witness {
        kind: FailKind::Reach,
        h: h.clone(),
        prefix: walk_back(&parent, s, t),
        cycle: Vec::new(),
        x_card: x.cardinality(),
    };
    let verified = verify_witness(g, s, t, &witness);
    let recover_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let rules = localize_rules(g, &witness, loc);
    let locate_ms = t1.elapsed().as_secs_f64() * 1000.0;
    Some(Explained {
        witness,
        rules,
        verified,
        recover_ms,
        locate_ms,
    })
}
