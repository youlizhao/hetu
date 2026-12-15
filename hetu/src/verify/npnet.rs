//! NP-Net: verifies a whole neighborhood of destination devices with one backward
//! traversal. The neighborhood is the inner area; the rest of the network (the outer area) is
//! materialized lazily, and entrance tunnels carry packet space between the two until the
//! verified spaces converge.

use crate::encode::EncodedNetwork;
use crate::verify::neighborhood::Neighborhood;
use crate::verify::{record_unreachable, REACHABLE, UNREACHABLE};
use biodivine_lib_bdd::Bdd;
use crate::model::device::Device;
use crate::model::port::DevicePort;
use crate::model::topology::Topology;
use crate::model::{space, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

struct Tunnel {
    pub device_port: DevicePort,
    pub arrive_spaces: Vec<Bdd>,
    pub verified_space: Bdd,
}

impl Tunnel {
    pub fn verified_space_prune(&mut self, predicate: &Bdd) -> Bdd {
        let extra_space = predicate.and_not(&self.verified_space);
        if extra_space.is_false() {
            return extra_space;
        }
        self.verified_space = self.verified_space.or(&extra_space);
        extra_space
    }

    pub fn trans_space_to_peer_node(
        &mut self,
        inner_area: &mut HashMap<String, NpNetNode>,
        outer_area: &mut HashMap<String, NpNetNode>,
    ) {
        let aggre_space = self
            .arrive_spaces
            .iter()
            .fold(space::empty(), |acc, space| acc.or(space));
        self.arrive_spaces.clear();
        let dst_node_name = self.device_port.peer_device();
        if inner_area.contains_key(dst_node_name) {
            let dst_node = inner_area.get_mut(dst_node_name).unwrap();
            dst_node.arrive_spaces.push(aggre_space.clone());
            dst_node.verified_space = dst_node.verified_space.or(&aggre_space);
        } else if outer_area.contains_key(dst_node_name) {
            let dst_node = outer_area.get_mut(dst_node_name).unwrap();
            dst_node.arrive_spaces.push(aggre_space.clone());
            dst_node.verified_space = dst_node.verified_space.or(&aggre_space);
        }
    }
}

struct NpNetNode {
    pub name: String,
    device: Arc<Device>,
    arrive_spaces: Vec<Bdd>,
    verified_space: Bdd,
}

impl NpNetNode {
    pub fn new(name: String) -> Self {
        Self {
            name: name.clone(),
            device: Arc::new(Device::new(name)),
            arrive_spaces: Vec::new(),
            verified_space: space::empty(),
        }
    }

    pub fn verified_space_prune(&mut self, predicate: &Bdd) -> Bdd {
        let extra_space = predicate.and_not(&self.verified_space);
        if extra_space.is_false() {
            return extra_space;
        }
        self.verified_space = self.verified_space.or(&extra_space);
        extra_space
    }
    pub fn arrive_space_aggregate_and_verify(&mut self) -> Bdd {
        let aggregated_space = self
            .arrive_spaces
            .iter()
            .fold(space::empty(), |acc, space| acc.or(space));
        self.verified_space = self.verified_space.or(&aggregated_space);
        self.arrive_spaces.clear();
        aggregated_space
    }
}

struct NpNetCtx {
    pub device_name: String,
    pub arrive_predicate: Bdd,
}

pub struct NpNet {
    neighborhood: Neighborhood,
    inner_area: HashMap<String, NpNetNode>,
    outer_area: HashMap<String, NpNetNode>,
    entrance: HashMap<(String, String), Tunnel>,
    devices: Arc<HashMap<String, Arc<Device>>>,
    topology: Arc<Topology>,
    all_subnet_space: Bdd,
    map_device_packet_space_bdd: Arc<HashMap<String, Bdd>>,
}

impl NpNet {
    pub fn new(network: &EncodedNetwork, neighborhood: Neighborhood) -> Self {
        let bdd = network.all_space.as_ref().unwrap().clone();
        let mut npnet = Self::gen_npnet(
            neighborhood,
            network.devices.clone(),
            network.topology.clone(),
            bdd,
            network.packet_space_by_device.clone(),
        );
        let nodes = npnet.gen_nodes();
        npnet.partition(nodes);
        npnet
    }

    fn gen_npnet(
        neighborhood: Neighborhood,
        devices: Arc<HashMap<String, Arc<Device>>>,
        topology: Arc<Topology>,
        all_subnet_space: Bdd,
        map_device_packet_space_bdd: Arc<HashMap<String, Bdd>>,
    ) -> Self {
        Self {
            neighborhood,
            inner_area: HashMap::default(),
            outer_area: HashMap::default(),
            entrance: HashMap::default(),
            devices,
            topology,
            all_subnet_space,
            map_device_packet_space_bdd,
        }
    }

    fn gen_nodes(&self) -> Vec<NpNetNode> {
        // Only pre-allocate nodes for devices that are inside the neighborhood
        // (inner area).  Outer-area nodes are created on demand during traversal,
        // avoiding the O(N) per-neighborhood allocation that causes ~1.3 GB of
        // peak RSS on large datasets when M neighborhoods run in parallel.
        self.devices
            .iter()
            .filter(|(name, _)| self.neighborhood.is_neighborhood_node(name.as_str()))
            .map(|(name, device)| {
                let mut node = NpNetNode::new(name.clone());
                node.device = Arc::clone(device);
                node
            })
            .collect()
    }

    fn partition(&mut self, nodes: Vec<NpNetNode>) {
        // All nodes returned by gen_nodes are neighborhood nodes → inner_area.
        for node in nodes {
            self.inner_area.insert(node.name.clone(), node);
        }

        // Create inner→outer entrance tunnels by scanning the ports of every
        // inner node.  Outer→inner tunnels are created lazily when an outer node
        // is first materialised (see ensure_outer_node).
        let inner_names: Vec<String> = self.inner_area.keys().cloned().collect();
        for node_name in &inner_names {
            let ports = match self.topology.device_ports().get(node_name) {
                Some(p) => p.clone(),
                None => continue,
            };
            for (port_name, device_port) in &ports {
                let peer_name = device_port.peer_device();
                if !self.inner_area.contains_key(peer_name) {
                    self.entrance
                        .entry((node_name.clone(), port_name.clone()))
                        .or_insert_with(|| Tunnel {
                            device_port: device_port.clone(),
                            arrive_spaces: Vec::new(),
                            verified_space: space::empty(),
                        });
                }
            }
        }
    }

    /// Lazily create an outer-area node for `device_name` if it does not yet
    /// exist and is not an inner node.  Also registers any outer→inner entrance
    /// tunnels for the newly created node so that subsequent traversals can
    /// propagate space back into the inner area if needed.
    fn ensure_outer_node(&mut self, device_name: &str) {
        if self.inner_area.contains_key(device_name) || self.outer_area.contains_key(device_name) {
            return;
        }
        let arc_dev = match self.devices.get(device_name) {
            Some(d) => Arc::clone(d),
            None => return,
        };
        let mut node = NpNetNode::new(device_name.to_string());
        node.device = arc_dev;
        self.outer_area.insert(device_name.to_string(), node);

        // Register outer→inner tunnels originating from this newly created node.
        // We need to clone the port set to avoid holding a borrow on self.network
        // while also mutably accessing self.entrance.
        let ports = match self.topology.device_ports().get(device_name) {
            Some(p) => p.clone(),
            None => return,
        };
        for (port_name, device_port) in &ports {
            let inner_peer = device_port.peer_device();
            if self.inner_area.contains_key(inner_peer) {
                self.entrance
                    .entry((device_name.to_string(), port_name.clone()))
                    .or_insert_with(|| Tunnel {
                        device_port: device_port.clone(),
                        arrive_spaces: Vec::new(),
                        verified_space: space::empty(),
                    });
            }
        }
    }
}

#[derive(Clone)]
pub enum TraversalType {
    Forward,
    Backward,
}

#[derive(Clone)]
pub enum InvariantType {
    Reachability,
}

impl NpNet {
    pub fn iterative_traversal(
        &mut self,
        traversal_type: TraversalType,
        invariant_type: InvariantType,
    ) {
        // Reachability is the only invariant: every traversal prunes already-verified space.
        let InvariantType::Reachability = invariant_type;
        self.init_marked_nodes_packet_space(traversal_type.clone());
        loop {
            self.traverse_inner_area(traversal_type.clone());
            if self.entrance_check() {
                break;
            }
            self.traverse_outer_area(traversal_type.clone());
            if self.entrance_check() {
                break;
            }
        }
    }

    fn init_marked_nodes_packet_space(&mut self, traversal_type: TraversalType) {
        let marked_nodes = self.neighborhood.marked_nodes();
        for (name, device) in marked_nodes {
            let start_node = self.inner_area.get_mut(name).unwrap();
            let device_bdd = space::src_device(device.device_id);
            let packet_space = match traversal_type {
                TraversalType::Forward => device_bdd.and(&self.all_subnet_space),
                TraversalType::Backward => device.dst_prefix_bdd.clone(),
            };
            start_node.arrive_spaces.push(packet_space);
        }
    }

    fn traverse_inner_area(&mut self, traversal_type: TraversalType) {
        let mut queue = Vec::new();
        for (node_name, node) in &mut self.inner_area {
            if node.arrive_spaces.is_empty() {
                continue;
            }
            queue.push(NpNetCtx {
                device_name: node_name.clone(),
                arrive_predicate: node.arrive_space_aggregate_and_verify(),
            });
        }

        while !queue.is_empty() {
            let mut indegree_check_set: HashSet<String> = HashSet::default();
            let size = queue.len();
            for _ in 0..size {
                let current_ctx = queue.remove(0);
                let current_node_name = current_ctx.device_name;
                let arrive_predicate = current_ctx.arrive_predicate;
                if let Some(ports) = self.topology.device_ports().get(&current_node_name) {
                    for (port_name, port) in ports {
                        let (dst_device_name, dst_port_name) = port.peer();
                        let dst_device = self.devices.get(dst_device_name).unwrap();
                        let intersection = match traversal_type {
                            TraversalType::Forward => {
                                let current_device = self.devices.get(&current_node_name).unwrap();
                                if current_device.has_port_space(port_name) {
                                    arrive_predicate.and(current_device.port_space(port_name))
                                } else {
                                    continue;
                                }
                            }
                            TraversalType::Backward => {
                                if dst_device.has_port_space(dst_port_name) {
                                    arrive_predicate.and(dst_device.port_space(dst_port_name))
                                } else {
                                    continue;
                                }
                            }
                        };
                        if intersection.is_false() {
                            continue;
                        }
                        if self.inner_area.contains_key(dst_device_name) {
                            let dst_node = self.inner_area.get_mut(dst_device_name).unwrap();
                            let mut arrive_space = intersection.clone();
                            {
                                arrive_space = dst_node.verified_space_prune(&arrive_space);
                            }
                            if !arrive_space.is_false() {
                                indegree_check_set.insert(dst_device_name.to_string());
                                dst_node.arrive_spaces.push(arrive_space);
                            }
                        }
                        let tunnel_key = (current_node_name.clone(), port_name.clone());
                        if let Some(tunnel) = self.entrance.get_mut(&tunnel_key) {
                            let mut arrive_space = intersection;
                            {
                                arrive_space = tunnel.verified_space_prune(&arrive_space);
                            }
                            if !arrive_space.is_false() {
                                tunnel.arrive_spaces.push(arrive_space);
                            }
                        }
                    }
                }
            }
            indegree_check_set.iter().for_each(|node_name| {
                let node = self.inner_area.get_mut(node_name).unwrap();
                let aggregated_space = node.arrive_space_aggregate_and_verify();
                queue.push(NpNetCtx {
                    device_name: node_name.clone(),
                    arrive_predicate: aggregated_space,
                });
            });
        }
    }

    fn entrance_check(&mut self) -> bool {
        let mut space_convergence = true;

        // Identify tunnel peers that have pending arrive_spaces but whose outer
        // node does not yet exist.  We collect them first (immutable scan) and
        // then create them (mutable), avoiding a borrow conflict.
        let outer_peers_to_create: Vec<String> = self
            .entrance
            .iter()
            .filter(|(_, t)| !t.arrive_spaces.is_empty())
            .filter_map(|(_, t)| {
                let (peer_name, _) = t.device_port.peer();
                if !self.inner_area.contains_key(peer_name)
                    && !self.outer_area.contains_key(peer_name)
                {
                    Some(peer_name.to_string())
                } else {
                    None
                }
            })
            .collect();

        for peer_name in outer_peers_to_create {
            self.ensure_outer_node(&peer_name);
        }

        for tunnel in self.entrance.values_mut() {
            if tunnel.arrive_spaces.is_empty() {
                continue;
            } else {
                space_convergence = false;
                tunnel.trans_space_to_peer_node(&mut self.inner_area, &mut self.outer_area);
            }
        }
        space_convergence
    }

    fn traverse_outer_area(&mut self, traversal_type: TraversalType) {
        let mut queue = Vec::new();
        for (node_name, node) in &mut self.outer_area {
            if node.arrive_spaces.is_empty() {
                continue;
            }
            queue.push(NpNetCtx {
                device_name: node_name.clone(),
                arrive_predicate: node.arrive_space_aggregate_and_verify(),
            });
        }

        while !queue.is_empty() {
            let mut indegree_check_set: HashSet<String> = HashSet::default();
            let size = queue.len();
            for _ in 0..size {
                let current_ctx = queue.remove(0);
                let current_node_name = current_ctx.device_name;
                let arrive_predicate = current_ctx.arrive_predicate;
                if let Some(ports) = self.topology.device_ports().get(&current_node_name) {
                    for (port_name, port) in ports {
                        let (dst_device_name, dst_port_name) = port.peer();
                        let dst_device = self.devices.get(dst_device_name).unwrap();
                        let intersection = match traversal_type {
                            TraversalType::Forward => {
                                let current_device = self.devices.get(&current_node_name).unwrap();
                                if current_device.has_port_space(port_name) {
                                    arrive_predicate.and(current_device.port_space(port_name))
                                } else {
                                    continue;
                                }
                            }
                            TraversalType::Backward => {
                                if dst_device.has_port_space(dst_port_name) {
                                    arrive_predicate.and(dst_device.port_space(dst_port_name))
                                } else {
                                    continue;
                                }
                            }
                        };
                        if intersection.is_false() {
                            continue;
                        }

                        // Lazily create an outer node for dst_device_name if it
                        // is not inner and has not been seen before.  We do the
                        // check-then-insert in two steps to avoid a simultaneous
                        // mutable borrow conflict: `dst_device_name` borrows from
                        // `self.network` (via `ports`/`port`), while the insert
                        // only touches `self.outer_area` – different struct fields,
                        // so Rust's field-splitting borrow rules permit this.
                        if !self.inner_area.contains_key(dst_device_name)
                            && !self.outer_area.contains_key(dst_device_name)
                        {
                            if let Some(arc_dev) = self.devices.get(dst_device_name).map(Arc::clone)
                            {
                                let mut node = NpNetNode::new(dst_device_name.to_string());
                                node.device = arc_dev;
                                self.outer_area.insert(dst_device_name.to_string(), node);

                                // Also register any outer→inner tunnels for this
                                // new node.  Clone the port set first to release
                                // the self.network borrow before touching
                                // self.entrance.
                                if let Some(port_set) =
                                    self.topology.device_ports().get(dst_device_name)
                                {
                                    let new_ports = port_set.clone();
                                    for (new_port_name, new_port) in &new_ports {
                                        let inner_peer = new_port.peer_device();
                                        if self.inner_area.contains_key(inner_peer) {
                                            self.entrance
                                                .entry((
                                                    dst_device_name.to_string(),
                                                    new_port_name.clone(),
                                                ))
                                                .or_insert_with(|| Tunnel {
                                                    device_port: new_port.clone(),
                                                    arrive_spaces: Vec::new(),
                                                    verified_space: space::empty(),
                                                });
                                        }
                                    }
                                }
                            }
                        }

                        if self.outer_area.contains_key(dst_device_name) {
                            let dst_node = self.outer_area.get_mut(dst_device_name).unwrap();
                            let mut arrive_space = intersection.clone();
                            {
                                arrive_space = dst_node.verified_space_prune(&arrive_space);
                            }
                            if !arrive_space.is_false() {
                                indegree_check_set.insert(dst_device_name.to_string());
                                dst_node.arrive_spaces.push(arrive_space);
                            }
                        }
                        let tunnel_key = (current_node_name.clone(), port_name.clone());
                        if let Some(tunnel) = self.entrance.get_mut(&tunnel_key) {
                            let mut arrive_space = intersection;
                            {
                                arrive_space = tunnel.verified_space_prune(&arrive_space);
                            }
                            if !arrive_space.is_false() {
                                tunnel.arrive_spaces.push(arrive_space);
                            }
                        }
                    }
                }
            }
            indegree_check_set.iter().for_each(|node_name| {
                let node = self.outer_area.get_mut(node_name).unwrap();
                let aggregated_space = node.arrive_space_aggregate_and_verify();
                queue.push(NpNetCtx {
                    device_name: node_name.clone(),
                    arrive_predicate: aggregated_space,
                });
            });
        }
    }
}

impl NpNet {
    pub fn check_reachability(
        &self,
        pair_devices: &HashSet<String>,
        traversal_type: TraversalType,
    ) {
        match traversal_type {
            TraversalType::Backward => self.backward_check_reachability(pair_devices),
            TraversalType::Forward => self.forward_check_reachability(pair_devices),
        }
    }

    pub fn backward_check_reachability(&self, pair_devices: &HashSet<String>) {
        let mut arrive_count = 0;
        let mut unreachable_count = 0;
        let dst_nodes = self.neighborhood.marked_nodes();
        for src_name in pair_devices {
            let src_node = match self
                .inner_area
                .get(src_name)
                .or_else(|| self.outer_area.get(src_name))
            {
                Some(node) => node,
                None => {
                    for dst_node_name in dst_nodes.keys().filter(|d| *d != src_name) {
                        unreachable_count += 1;
                        record_unreachable(src_name, dst_node_name);
                    }
                    continue;
                }
            };
            for (dst_node_name, device) in dst_nodes {
                if dst_node_name == src_name {
                    continue;
                }
                if device
                    .dst_prefix_bdd
                    .and_not(&src_node.verified_space)
                    .is_false()
                {
                    arrive_count += 1;
                } else {
                    unreachable_count += 1;
                    record_unreachable(src_name, dst_node_name);
                }
            }
        }
        REACHABLE.fetch_add(arrive_count, Ordering::SeqCst);
        UNREACHABLE.fetch_add(unreachable_count, Ordering::SeqCst);
    }

    pub fn forward_check_reachability(&self, pair_devices: &HashSet<String>) {
        let mut reach_cnt = 0;
        let mut unreach_cnt = 0;
        let src_nodes = self.neighborhood.marked_nodes();
        let dst_nodes: Vec<&NpNetNode> = pair_devices
            .iter()
            .map(|device_name| match self.inner_area.get(device_name) {
                Some(node) => node,
                None => self.outer_area.get(device_name).unwrap(),
            })
            .collect();

        dst_nodes.iter().for_each(|dst_node| {
            let dst_node_name = dst_node.name.clone();
            let Some(dst_node_subnet_space) = self.map_device_packet_space_bdd.get(&dst_node_name)
            else {
                return;
            };
            src_nodes.iter().for_each(|(src_node_name, src_node)| {
                if dst_node_name == *src_node_name {
                    return;
                }
                let src_device_space = space::src_device(src_node.device_id);
                let packet_space = src_device_space.and(dst_node_subnet_space);
                if !packet_space.and_not(&dst_node.verified_space).is_false() {
                    unreach_cnt += 1;
                    record_unreachable(src_node_name, &dst_node_name);
                } else {
                    reach_cnt += 1;
                }
            });
        });
        UNREACHABLE.fetch_add(unreach_cnt, Ordering::SeqCst);
        REACHABLE.fetch_add(reach_cnt, Ordering::SeqCst);
    }
}
