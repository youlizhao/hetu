//! Rule localization: given a packet space on a hop, find the FIB rules of that device
//! that forward part of it. Each device's rule hits are grouped by prefix length, and a
//! layer whose union misses the space is skipped as a whole.

use crate::model::encode_state::{EncodeStateTable, RuleHit};
use biodivine_lib_bdd::Bdd;

/// A located rule, for printing.
#[derive(Clone, Debug)]
pub struct RuleHitSummary {
    pub index: usize,
    pub ip: String,
    pub prefix_len: usize,
    pub ports: Vec<String>,
}

impl From<&RuleHit> for RuleHitSummary {
    fn from(r: &RuleHit) -> Self {
        Self {
            index: r.index,
            ip: r.ip.clone(),
            prefix_len: r.prefix_len,
            ports: r.ports.clone(),
        }
    }
}

/// Rules of `table` whose hit intersects `p`, in encoding order.
pub fn locate_rules(table: &EncodeStateTable, p: &Bdd) -> Vec<RuleHitSummary> {
    if p.is_false() || table.layers.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for layer in &table.layers {
        if p.and(&layer.cand_space).is_false() {
            continue;
        }
        for r in &layer.rules {
            if !p.and(&r.hit).is_false() {
                hits.push(RuleHitSummary::from(r));
            }
        }
    }
    hits
}
