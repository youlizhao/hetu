//! The forwarding graph that stages 2 and 3 work on.
//!
//! Nodes are all devices, sorted by name (node id = position). There is one edge per
//! device port that forwards something (`Device::has_port_space`) and whose peer is a
//! device; its label `F(e)` is the port's packet space. Edges are sorted by
//! `(tail, head, port name)` and numbered in that order, so edge ids are deterministic
//! across runs.
//!
//! For Algorithm S5:
//! - `covered[v] = C_v ∨ T_v`, where `C_v = ⋁_e F(v, e)` is the union of outgoing edge
//!   predicates and `T_v` is the local delivery space (`local_delivery[v]`).
//! - `z[v]` is the explicit discard space (`NULL` FIB rules).

use crate::model::space;
use crate::encode::EncodedNetwork;
use biodivine_lib_bdd::Bdd;
use std::collections::HashMap;
use std::sync::Arc;

/// How local delivery spaces `T_v` are populated in [`DetectGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryMode {
    /// Use FIB `self->self` rules whenever any device in the network has them; otherwise
    /// fall back to `PacketSpace` for edge devices (for synthetic topologies that omit
    /// `self->self` local-delivery routes).
    Auto,
    /// Only FIB `self->self` rules populate `T_v`.
    SelfRulesOnly,
    /// Fold each edge device's destination packet space `D(v)` into `T_v` and subtract it
    /// from `v`'s outgoing edges so locally delivered traffic terminates at `v`.
    PacketSpace,
}

/// One forwarding edge.
pub struct DetectEdge {
    pub eid: u32,
    pub to: u32,
    /// `F(e)`: the packet space forwarded along this edge.
    pub space: Bdd,
}

/// Devices as nodes, port predicates as edge labels.
pub struct DetectGraph {
    pub names: Vec<Arc<str>>,
    pub adj: Vec<Vec<DetectEdge>>,
    /// `C_v ∨ T_v`: union of `v`'s outgoing edge spaces and local delivery space.
    pub covered: Vec<Bdd>,
    /// `T_v`: locally delivered packet space at `v`.
    pub local_delivery: Vec<Bdd>,
    /// `Z_v`: explicitly discarded packet space (`NULL` FIB rules) at `v`.
    pub z: Vec<Bdd>,
    pub bdd_false: Bdd,
    pub bdd_true: Bdd,
    /// Output port of each edge, indexed by edge id.
    pub ports: Vec<Arc<str>>,
    name_to_id: HashMap<Arc<str>, u32>,
}

impl DetectGraph {
    /// Builds the forwarding graph with [`DeliveryMode::Auto`].
    pub fn new(network: &EncodedNetwork) -> Self {
        Self::with_delivery(network, DeliveryMode::Auto).0
    }

    /// Builds the forwarding graph with the requested local-delivery mode. Also returns
    /// whether `PacketSpace` fallback was applied.
    pub fn with_delivery(network: &EncodedNetwork, mode: DeliveryMode) -> (Self, bool) {
        let mut names: Vec<&String> = network.devices.keys().collect();
        names.sort();
        let names: Vec<Arc<str>> = names.into_iter().map(|n| Arc::from(n.as_str())).collect();
        let name_to_id: HashMap<Arc<str>, u32> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i as u32))
            .collect();

        let bdd_false = space::empty();
        let bdd_true = space::full();
        let n = names.len();

        let has_self_rules = names
            .iter()
            .any(|name| !network.devices[name.as_ref()].local_space().is_false());
        let use_ps = match mode {
            DeliveryMode::Auto => !has_self_rules,
            DeliveryMode::SelfRulesOnly => false,
            DeliveryMode::PacketSpace => true,
        };

        let mut local_delivery: Vec<Bdd> = Vec::with_capacity(n);
        let mut z: Vec<Bdd> = Vec::with_capacity(n);
        let mut edge_ps_override: Vec<Option<&Bdd>> = vec![None; n];

        for (u, name) in names.iter().enumerate() {
            let device = &network.devices[name.as_ref()];
            let mut local = device.local_space().clone();
            if use_ps && network.edge_devices.contains(name.as_ref()) {
                if let Some(ps) = network.packet_space_by_device.get(name.as_ref()) {
                    if !ps.is_false() {
                        local = if local.is_false() {
                            ps.clone()
                        } else {
                            local.or(ps)
                        };
                        edge_ps_override[u] = Some(ps);
                    }
                }
            }
            local_delivery.push(local);
            z.push(device.null_space().clone());
        }

        let ports_by_device = network.topology.device_ports();
        let mut raw: Vec<(u32, u32, Arc<str>, Bdd)> = Vec::new();
        for (u, name) in names.iter().enumerate() {
            let Some(ports) = ports_by_device.get(name.as_ref()) else {
                continue;
            };
            let device = &network.devices[name.as_ref()];
            for port in ports.values() {
                let Some(&v) = name_to_id.get(port.peer_device()) else {
                    continue;
                };
                if !device.has_port_space(port.port_name()) {
                    continue;
                }
                let mut sp = device.port_space(port.port_name()).clone();
                if let Some(ps) = edge_ps_override[u] {
                    sp = sp.and_not(ps);
                }
                if sp.is_false() {
                    continue;
                }
                raw.push((u as u32, v, Arc::from(port.port_name()), sp));
            }
        }
        raw.sort_by(|a, b| (a.0, a.1, a.2.as_ref()).cmp(&(b.0, b.1, b.2.as_ref())));

        let mut adj: Vec<Vec<DetectEdge>> = (0..n).map(|_| Vec::new()).collect();
        let mut ports = Vec::with_capacity(raw.len());
        for (eid, (u, v, port, sp)) in raw.into_iter().enumerate() {
            adj[u as usize].push(DetectEdge {
                eid: eid as u32,
                to: v,
                space: sp,
            });
            ports.push(port);
        }

        let covered: Vec<Bdd> = (0..n)
            .map(|u| {
                let mut items: Vec<Bdd> = adj[u].iter().map(|e| e.space.clone()).collect();
                if !local_delivery[u].is_false() {
                    items.push(local_delivery[u].clone());
                }
                space::tree_or(items, &bdd_false)
            })
            .collect();

        (
            DetectGraph {
                names,
                adj,
                covered,
                local_delivery,
                z,
                bdd_false,
                bdd_true,
                ports,
                name_to_id,
            },
            use_ps,
        )
    }

    /// Builds a graph directly from nodes, edges, local-delivery spaces and explicit-drop
    /// spaces (used by unit tests here and in `pdfs-pbfs`).
    pub fn from_parts(
        names: &[&str],
        edges: &[(u32, u32, &str, Bdd)],
        local_delivery: Vec<Bdd>,
        z: Vec<Bdd>,
    ) -> Self {
        let bdd_false = space::empty();
        let bdd_true = space::full();
        let n = names.len();
        let names: Vec<Arc<str>> = names.iter().map(|&s| Arc::from(s)).collect();
        let name_to_id: HashMap<Arc<str>, u32> = names
            .iter()
            .enumerate()
            .map(|(i, name)| (name.clone(), i as u32))
            .collect();
        let mut adj: Vec<Vec<DetectEdge>> = (0..n).map(|_| Vec::new()).collect();
        let mut ports: Vec<Arc<str>> = Vec::with_capacity(edges.len());
        for (eid, (u, v, port, sp)) in edges.iter().enumerate() {
            adj[*u as usize].push(DetectEdge {
                eid: eid as u32,
                to: *v,
                space: sp.clone(),
            });
            ports.push(Arc::from(*port));
        }
        let covered: Vec<Bdd> = (0..n)
            .map(|u| {
                let mut items: Vec<Bdd> = adj[u].iter().map(|e| e.space.clone()).collect();
                if !local_delivery[u].is_false() {
                    items.push(local_delivery[u].clone());
                }
                space::tree_or(items, &bdd_false)
            })
            .collect();
        DetectGraph {
            names,
            adj,
            covered,
            local_delivery,
            z,
            bdd_false,
            bdd_true,
            ports,
            name_to_id,
        }
    }

    /// Number of nodes.
    pub fn n(&self) -> usize {
        self.adj.len()
    }

    /// Number of edges.
    pub fn edge_count(&self) -> usize {
        self.ports.len()
    }

    pub fn name_id(&self, name: &str) -> Option<u32> {
        self.name_to_id.get(name).copied()
    }

    /// Reverse adjacency with O(1) edge access: `rix[w] = [(u, position of the edge in
    /// adj[u])]`.
    pub fn reverse_index(&self) -> Vec<Vec<(u32, u32)>> {
        let mut rix: Vec<Vec<(u32, u32)>> = (0..self.n()).map(|_| Vec::new()).collect();
        for (u, es) in self.adj.iter().enumerate() {
            for (p, e) in es.iter().enumerate() {
                rix[e.to as usize].push((u as u32, p as u32));
            }
        }
        rix
    }
}
