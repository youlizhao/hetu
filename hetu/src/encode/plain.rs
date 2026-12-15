//! Plain rule encoding (HeTu w/o NP-BDD): the same rule semantics as `npbdd`, computed with
//! direct BDD operations on every rule, with no predicate table, ids or caches.

use super::DeviceContext;
use biodivine_lib_bdd::Bdd;
use crate::model::device::Device;
use crate::model::forward_action::ForwardAction;
use crate::model::lec::Lec;
use crate::model::{space, HashMap, HashSet};
use std::sync::Arc;

pub(crate) fn encode_device_rules(device_name: &str, device: &mut Device, ctx: &DeviceContext) {
    let Some(topo_ports) = ctx.ports_by_device.get(device_name) else {
        return;
    };
    if device.rules().is_empty() {
        return;
    }

    let false_bdd = ctx.false_bdd;
    let mut covered = false_bdd.clone();
    let mut predicate_by_port: HashMap<String, Bdd> = HashMap::default();
    let self_port = format!("{device_name}->{device_name}");
    let mut local_hits: Vec<Bdd> = Vec::new();
    let mut null_hits: Vec<Bdd> = Vec::new();

    for rule in device.rules() {
        let prefix = rule.ip();
        let prefix_len = rule.prefix_len();
        if !prefix.starts_with(ctx.common_prefix) && prefix_len != 0 {
            continue;
        }

        let prefix_bdd = space::prefix(prefix, prefix_len);
        if ctx.all_space.and(&prefix_bdd).is_false() {
            continue;
        }

        let not_covered = covered.not();
        let hit = prefix_bdd.and(&not_covered);
        if hit.is_false() {
            continue;
        }
        covered = covered.or(&hit);

        let action = rule.forward_action();
        if action.forward_type().eq_ignore_ascii_case("NULL") {
            null_hits.push(hit);
            continue;
        }
        if !action.ports().is_empty() && action.ports().iter().all(|p| *p == self_port) {
            local_hits.push(hit);
            continue;
        }
        for port in action.ports() {
            if !topo_ports.contains_key(port) {
                continue;
            }
            let predicate = predicate_by_port
                .entry(port.clone())
                .or_insert_with(|| false_bdd.clone());
            *predicate = predicate.or(&hit);
        }
    }

    // Ports with equal predicates share one Arc, as the predicate table would.
    let mut dedup: Vec<Arc<Bdd>> = Vec::new();
    let lecs: HashSet<Lec> = predicate_by_port
        .into_iter()
        .map(|(port, bdd)| {
            let predicate = match dedup.iter().find(|a| ***a == bdd) {
                Some(existing) => Arc::clone(existing),
                None => {
                    let arc = Arc::new(bdd);
                    dedup.push(Arc::clone(&arc));
                    arc
                }
            };
            Lec::new(ForwardAction::new("ALL".to_owned(), vec![port]), predicate)
        })
        .collect();
    device.compute_forwardable_space(&lecs);
    device.merge_lecs_into_ports(lecs);
    if !local_hits.is_empty() {
        device.set_local_space(space::tree_or(local_hits, false_bdd));
    }
    if !null_hits.is_empty() {
        device.set_null_space(space::tree_or(null_hits, false_bdd));
    }
}
