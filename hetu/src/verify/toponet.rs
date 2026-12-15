//! TopoNet-style verification (HeTu w/o NP-Net): every device is a node, and each
//! destination's packet space is flooded backward until no node's verified space grows.

use crate::encode::EncodedNetwork;
use crate::verify::context::Ctx;
use crate::verify::topo_node::TopoNode;
use crate::verify::{record_unreachable, REACHABLE, UNREACHABLE};
use biodivine_lib_bdd::Bdd;
use crate::model::forward_action::ForwardAction;
use crate::model::lec::Lec;
use crate::model::{space, HashMap};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Per-device port LECs rebuilt from the encoded port spaces.
pub fn device_lecs(network: &EncodedNetwork) -> HashMap<String, Vec<Lec>> {
    network
        .devices
        .par_iter()
        .map(|(device_name, device)| {
            let lecs = device
                .port_spaces()
                .map(|(port_name, space)| {
                    Lec::new(
                        ForwardAction::new("ALL".to_owned(), vec![port_name.clone()]),
                        Arc::clone(space),
                    )
                })
                .collect();
            (device_name.clone(), lecs)
        })
        .collect()
}

/// Reachability of every edge device toward `dst_name`.
pub fn verify_toward(
    network: &EncodedNetwork,
    dst_name: &str,
    device_lecs: &HashMap<String, Vec<Lec>>,
) {
    let Some(dst_space) = network.packet_space_by_device.get(dst_name) else {
        return;
    };
    let edge_devices = &network.edge_devices;
    let ports_by_device = network.topology.device_ports();
    let mut nodes: HashMap<&str, TopoNode> = device_lecs
        .iter()
        .filter(|(name, _)| name.as_str() != dst_name)
        .map(|(name, lecs)| {
            let mut node = TopoNode::new(name.clone());
            node.init_cib(ports_by_device.get(name), dst_space, lecs);
            (name.as_str(), node)
        })
        .collect();

    let mut queue = VecDeque::from([Ctx::new(dst_name.to_string(), dst_space.clone(), 1)]);
    // Space already pushed onward from each device (saturation guard).
    let mut propagated: HashMap<String, Bdd> = HashMap::default();
    while let Some(ctx) = queue.pop_front() {
        let Some(ports) = ports_by_device.get(ctx.device_name()) else {
            continue;
        };
        for port in ports.values() {
            let (peer_device, peer_port) = port.peer();
            let Some(node) = nodes.get_mut(peer_device) else {
                continue;
            };
            if !node.count_check(peer_port, &ctx, edge_devices) {
                continue;
            }
            let out = node.cib_out();
            if out.count() != 1 {
                continue;
            }
            let new_pred = out.predicate();
            let old = propagated
                .get(peer_device)
                .cloned()
                .unwrap_or_else(space::empty);
            if new_pred.and_not(&old).is_false() {
                continue;
            }
            propagated.insert(peer_device.to_string(), old.or(new_pred));
            queue.push_back(Ctx::new(peer_device.to_string(), new_pred.clone(), 1));
        }
    }

    for src in edge_devices.iter().filter(|src| src.as_str() != dst_name) {
        let reachable = nodes
            .get(src.as_str())
            .is_some_and(|node| node.is_reachable(dst_space));
        if reachable {
            REACHABLE.fetch_add(1, Ordering::Relaxed);
        } else {
            UNREACHABLE.fetch_add(1, Ordering::Relaxed);
            record_unreachable(src, dst_name);
        }
    }
}
