//! Full-space LPM rule encoding for Algorithm S5 failure detection.
//!
//! Unlike the endpoint-pruned encoders used for all-pair reachability, Algorithm S5
//! reasons over the entire IPv4 header space (`⊤`), so every FIB rule is encoded without
//! `common_prefix` or `all_space` pruning:
//! - Rules are grouped by descending `prefix_len`. Within one prefix length, distinct
//!   masked prefixes are pairwise disjoint, so duplicates are dropped in O(1) via a
//!   masked-address set and the layer is merged into `used_space` once via balanced
//!   [`space::tree_or`] (O(R log R) total merges).
//! - Explicit discard (`NULL`) rules consume LPM priority (`used_space`) and are collected
//!   into `device.null_space` (`Z_v`) without emitting forwarding edges.
//! - Local delivery (`self->self`) rules consume LPM priority and are collected into
//!   `device.local_space` (`T_v`) without emitting forwarding edges.

use super::{DeviceContext, EncodeMode};
use biodivine_lib_bdd::Bdd;
use crate::model::device::Device;
use crate::model::encode_state::{EncodeStateTable, RuleHit};
use crate::model::forward_action::ForwardAction;
use crate::model::lec::Lec;
use crate::model::{space, HashMap, HashSet};
use crate::np_bdd::{BddTable, LayerCache};
use std::net::IpAddr;
use std::sync::Arc;

pub(crate) fn encode_device_rules(
    device_name: &str,
    device: &mut Device,
    ctx: &DeviceContext,
    mode: EncodeMode,
) {
    let Some(topo_ports) = ctx.ports_by_device.get(device_name) else {
        return;
    };
    let rules = device.rules();
    if rules.is_empty() {
        return;
    }

    let false_bdd = ctx.false_bdd;
    let mut used_space = false_bdd.clone();
    let self_port = format!("{device_name}->{device_name}");
    let mut local_hits: Vec<Bdd> = Vec::new();
    let mut null_hits: Vec<Bdd> = Vec::new();
    let mut port_hits: HashMap<String, Vec<Bdd>> = HashMap::default();
    let mut encode_state = ctx.record_rule_hits.then(EncodeStateTable::new);

    let mut idx = 0usize;
    while idx < rules.len() {
        let layer_plen = rules[idx].prefix_len();
        let mut end = idx + 1;
        while end < rules.len() && rules[end].prefix_len() == layer_plen {
            end += 1;
        }

        let mut seen_keys: HashSet<u128> = HashSet::default();
        let mut layer_used_hits: Vec<Bdd> = Vec::new();
        let mut layer_state_hits: Vec<Bdd> = Vec::new();
        let mut layer_rules: Vec<RuleHit> = Vec::new();

        for (offset, rule) in rules[idx..end].iter().enumerate() {
            let rule_index = idx + offset;
            let rule_ip = rule.ip();
            if let Some(key) = mask_prefix_key(rule_ip, layer_plen) {
                if !seen_keys.insert(key) {
                    continue;
                }
            }

            let prefix_bdd = match mode {
                EncodeMode::NpBdd => {
                    let id = LayerCache::l2_encode_rule(rule_ip, layer_plen);
                    (*BddTable::bdd(id).unwrap()).clone()
                }
                EncodeMode::Plain => space::prefix(rule_ip, layer_plen),
            };

            let hit = if used_space.is_false() {
                prefix_bdd
            } else {
                prefix_bdd.and_not(&used_space)
            };
            if hit.is_false() {
                continue;
            }
            layer_used_hits.push(hit.clone());

            let action = rule.forward_action();
            // Explicit discard (`NULL`): record in Z_v (null_space) and encode_state.
            if action.forward_type().eq_ignore_ascii_case("NULL") {
                if encode_state.is_some() {
                    null_hits.push(hit.clone());
                    layer_state_hits.push(hit.clone());
                    layer_rules.push(RuleHit {
                        index: rule_index,
                        ip: rule_ip.to_string(),
                        prefix_len: layer_plen,
                        ports: vec!["NULL".to_string()],
                        hit,
                    });
                } else {
                    null_hits.push(hit);
                }
                continue;
            }

            // Local delivery (`self->self`): record in T_v (local_space).
            if !action.ports().is_empty() && action.ports().iter().all(|p| *p == self_port) {
                if encode_state.is_some() {
                    local_hits.push(hit.clone());
                    layer_state_hits.push(hit.clone());
                    layer_rules.push(RuleHit {
                        index: rule_index,
                        ip: rule_ip.to_string(),
                        prefix_len: layer_plen,
                        ports: vec![self_port.clone()],
                        hit,
                    });
                } else {
                    local_hits.push(hit);
                }
                continue;
            }

            let mut kept_ports: Vec<String> = Vec::new();
            for port in action.ports() {
                if topo_ports.contains_key(port) {
                    kept_ports.push(port.clone());
                    port_hits.entry(port.clone()).or_default().push(hit.clone());
                }
            }
            if encode_state.is_some() && !kept_ports.is_empty() {
                layer_state_hits.push(hit.clone());
                layer_rules.push(RuleHit {
                    index: rule_index,
                    ip: rule_ip.to_string(),
                    prefix_len: layer_plen,
                    ports: kept_ports,
                    hit,
                });
            }
        }

        if !layer_used_hits.is_empty() {
            let layer_union = space::tree_or(layer_used_hits, false_bdd);
            used_space = if used_space.is_false() {
                layer_union
            } else {
                used_space.or(&layer_union)
            };
        }
        if let Some(state) = encode_state.as_mut() {
            if !layer_rules.is_empty() {
                let cand = space::tree_or(layer_state_hits, false_bdd);
                state.push_layer(layer_plen, cand, layer_rules);
            }
        }

        idx = end;
    }

    let mut dedup: Vec<Arc<Bdd>> = Vec::new();
    let lecs: HashSet<Lec> = port_hits
        .into_iter()
        .filter_map(|(port, hits)| {
            let bdd = space::tree_or(hits, false_bdd);
            if bdd.is_false() {
                return None;
            }
            let predicate = match dedup.iter().find(|a| ***a == bdd) {
                Some(existing) => Arc::clone(existing),
                None => {
                    let arc = Arc::new(bdd);
                    dedup.push(Arc::clone(&arc));
                    arc
                }
            };
            Some(Lec::new(
                ForwardAction::new("ALL".to_owned(), vec![port]),
                predicate,
            ))
        })
        .collect();

    device.compute_forwardable_space(&lecs);
    device.merge_lecs_into_ports(lecs);
    device.set_local_space(space::tree_or(local_hits, false_bdd));
    device.set_null_space(space::tree_or(null_hits, false_bdd));
    if let Some(state) = encode_state {
        device.set_encode_state(state);
    }
}

fn mask_prefix_key(ip: &str, plen: usize) -> Option<u128> {
    let addr: IpAddr = ip.parse().ok()?;
    Some(match addr {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            let mask = if plen == 0 {
                0u32
            } else if plen >= 32 {
                u32::MAX
            } else {
                !0u32 << (32 - plen)
            };
            (bits & mask) as u128
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            let mask = if plen == 0 {
                0u128
            } else if plen >= 128 {
                u128::MAX
            } else {
                !0u128 << (128 - plen)
            };
            bits & mask
        }
    })
}
