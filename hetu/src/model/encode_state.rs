//! Per-device record of each rule's effective hit space, kept for rule localization.

use biodivine_lib_bdd::Bdd;

/// Effective hit of one FIB rule after longest-prefix encoding: the packets it actually
/// forwards (its prefix minus everything matched by longer prefixes).
#[derive(Clone)]
pub struct RuleHit {
    /// Position of the rule in the device's sorted FIB.
    pub index: usize,
    pub ip: String,
    pub prefix_len: usize,
    pub ports: Vec<String>,
    pub hit: Bdd,
}

/// The rules of one prefix length, with the union of their hits.
#[derive(Clone)]
pub struct LayerState {
    pub prefix_len: usize,
    /// Union of the hits in this layer; a query that misses it skips the whole layer.
    pub cand_space: Bdd,
    pub rules: Vec<RuleHit>,
}

/// Rule hits of one device, grouped into layers in encoding (longest-prefix-first) order.
#[derive(Clone, Default)]
pub struct EncodeStateTable {
    pub layers: Vec<LayerState>,
}

impl EncodeStateTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a rule hit to the current layer, or opens a new one when the prefix length
    /// changes (callers push rules in descending prefix length).
    pub fn push_hit(
        &mut self,
        index: usize,
        ip: String,
        prefix_len: usize,
        ports: Vec<String>,
        hit: Bdd,
        false_bdd: &Bdd,
    ) {
        if let Some(layer) = self.layers.last_mut() {
            if layer.prefix_len == prefix_len {
                layer.cand_space = layer.cand_space.or(&hit);
                layer.rules.push(RuleHit {
                    index,
                    ip,
                    prefix_len,
                    ports,
                    hit,
                });
                return;
            }
        }
        let cand_space = false_bdd.or(&hit);
        self.layers.push(LayerState {
            prefix_len,
            cand_space,
            rules: vec![RuleHit {
                index,
                ip,
                prefix_len,
                ports,
                hit,
            }],
        });
    }

    /// Appends a pre-aggregated prefix-length layer (used by the full-space encoder).
    pub fn push_layer(&mut self, prefix_len: usize, cand_space: Bdd, rules: Vec<RuleHit>) {
        if !rules.is_empty() && !cand_space.is_false() {
            self.layers.push(LayerState {
                prefix_len,
                cand_space,
                rules,
            });
        }
    }
}
