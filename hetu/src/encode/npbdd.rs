//! NP-BDD rule encoding (HeTu). Rules are processed longest prefix first; for each rule
//!   hit  = prefix ∧ ¬used,   used = used ∨ hit,   port = port ∨ hit  (for each output port)
//! with every BDD replaced by its table id and every step served from the cache layers.

use super::DeviceContext;
use crate::model::device::Device;
use crate::model::encode_state::EncodeStateTable;
use crate::model::forward_action::ForwardAction;
use crate::model::lec::Lec;
use crate::model::{HashMap, HashSet};
use crate::np_bdd::{BddTable, LayerCache};

pub(crate) fn encode_device_rules(device_name: &str, device: &mut Device, ctx: &DeviceContext) {
    let Some(topo_ports) = ctx.ports_by_device.get(device_name) else {
        return;
    };
    if device.rules().is_empty() {
        return;
    }

    BddTable::clear_scratch();
    let false_id = BddTable::insert_pinned(ctx.false_bdd.clone());
    let mut covered_id = false_id;
    let mut predicate_by_port: HashMap<String, u32> = HashMap::default();
    let self_port = format!("{device_name}->{device_name}");
    let mut local_hits = Vec::new();
    let mut null_hits = Vec::new();
    let mut encode_state = ctx.record_rule_hits.then(EncodeStateTable::new);

    for (rule_index, rule) in device.rules().iter().enumerate() {
        let prefix = rule.ip();
        let prefix_len = rule.prefix_len();
        if !prefix.starts_with(ctx.common_prefix) && prefix_len != 0 {
            continue;
        }

        // Ephemeral table: the previous rule's results not in the state are dropped.
        BddTable::end_step();
        let mut port_names = Vec::new();
        let mut port_ids = Vec::new();
        for port in rule.forward_action().ports() {
            if !topo_ports.contains_key(port) {
                continue;
            }
            port_names.push(port.clone());
            port_ids.push(predicate_by_port.get(port).copied().unwrap_or(false_id));
        }

        if let Some((next_covered_id, merged_ids)) =
            LayerCache::l1_complete_rule(rule, covered_id, &port_ids)
        {
            if let Some(state) = encode_state.as_mut() {
                // An L1 entry is only stored for a relevant rule with a non-empty hit and at
                // least one port, so the hit is recomputed from the covered space it skipped.
                let prefix_id = LayerCache::l2_encode_rule(prefix, prefix_len);
                let prefix_bdd = BddTable::bdd(prefix_id).unwrap();
                let covered = BddTable::bdd(covered_id).unwrap();
                let hit = prefix_bdd.and_not(&covered);
                state.push_hit(
                    rule_index,
                    prefix.to_string(),
                    prefix_len,
                    port_names.clone(),
                    hit,
                    ctx.false_bdd,
                );
            }
            set_covered(&mut covered_id, next_covered_id);
            apply_port_predicates(&mut predicate_by_port, &port_names, &merged_ids);
            continue;
        }

        let prefix_id = LayerCache::l2_encode_rule(prefix, prefix_len);
        if !LayerCache::cached_relevance(ctx.all_space_id, prefix_id) {
            continue;
        }

        let used_space_id = covered_id;
        let (hit_id, next_covered_id) = LayerCache::l2_cal_hit(prefix_id, used_space_id);
        set_covered(&mut covered_id, next_covered_id);
        if BddTable::is_empty(hit_id) {
            continue;
        }
        if port_ids.is_empty() {
            let action = rule.forward_action();
            if action.forward_type().eq_ignore_ascii_case("NULL") {
                let hit = (*BddTable::bdd(hit_id).unwrap()).clone();
                if let Some(state) = encode_state.as_mut() {
                    state.push_hit(
                        rule_index,
                        prefix.to_string(),
                        prefix_len,
                        vec!["NULL".to_string()],
                        hit.clone(),
                        ctx.false_bdd,
                    );
                }
                null_hits.push(hit);
            } else if !action.ports().is_empty() && action.ports().iter().all(|p| *p == self_port)
            {
                local_hits.push((*BddTable::bdd(hit_id).unwrap()).clone());
            }
            continue;
        }
        if let Some(state) = encode_state.as_mut() {
            let hit = BddTable::bdd(hit_id).unwrap();
            state.push_hit(
                rule_index,
                prefix.to_string(),
                prefix_len,
                port_names.clone(),
                (*hit).clone(),
                ctx.false_bdd,
            );
        }

        let merged_ids = LayerCache::l2_merge_port_space(hit_id, &port_ids);
        LayerCache::l1_cache_result(rule, used_space_id, &port_ids, next_covered_id, &merged_ids);
        apply_port_predicates(&mut predicate_by_port, &port_names, &merged_ids);
    }

    let lecs: HashSet<Lec> = predicate_by_port
        .into_iter()
        .map(|(port, predicate_id)| {
            Lec::new(
                ForwardAction::new("ALL".to_owned(), vec![port]),
                BddTable::bdd(predicate_id).unwrap(),
            )
        })
        .collect();
    BddTable::clear_scratch();
    device.compute_forwardable_space(&lecs);
    device.merge_lecs_into_ports(lecs);
    if !local_hits.is_empty() {
        device.set_local_space(crate::model::space::tree_or(local_hits, ctx.false_bdd));
    }
    if !null_hits.is_empty() {
        device.set_null_space(crate::model::space::tree_or(null_hits, ctx.false_bdd));
    }
    if let Some(state) = encode_state {
        device.set_encode_state(state);
    }
}

fn apply_port_predicates(
    predicate_by_port: &mut HashMap<String, u32>,
    port_names: &[String],
    merged_ids: &[u32],
) {
    for (port, &predicate_id) in port_names.iter().zip(merged_ids.iter()) {
        BddTable::hold(predicate_id);
        if let Some(old) = predicate_by_port.insert(port.clone(), predicate_id) {
            BddTable::release(old);
        }
    }
}

/// Moves the covered space to `next`, keeping its body held in ephemeral mode.
fn set_covered(covered_id: &mut u32, next: u32) {
    BddTable::hold(next);
    BddTable::release(*covered_id);
    *covered_id = next;
}
