//! Neighborhoods: groups of destination devices (and the devices around them) that NP-Net
//! verifies together.

use crate::encode::EncodedNetwork;
use biodivine_lib_bdd::Bdd;
use crate::model::{HashMap, HashSet};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct PacketSpaceAwareDevice {
    pub device_name: String,
    pub dst_prefix_bdd: Bdd,
    pub device_id: usize,
}

impl PacketSpaceAwareDevice {
    pub fn new(device_name: String, dst_prefix_bdd: Bdd, device_id: usize) -> Self {
        Self {
            device_name,
            dst_prefix_bdd,
            device_id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Neighborhood {
    local_marked_nodes: HashMap<String, PacketSpaceAwareDevice>,
    local_normal_nodes: HashSet<String>,
}

impl Neighborhood {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_marked_node(&mut self, packet_space_aware_device: PacketSpaceAwareDevice) {
        self.local_marked_nodes.insert(
            packet_space_aware_device.device_name.clone(),
            packet_space_aware_device,
        );
    }

    pub fn add_normal_node(&mut self, node: String) {
        self.local_normal_nodes.insert(node);
    }

    pub fn is_neighborhood_node(&self, device_name: &str) -> bool {
        self.local_marked_nodes.contains_key(device_name)
            || self.local_normal_nodes.contains(device_name)
    }

    pub fn is_marked_node(&self, device_name: &str) -> bool {
        self.local_marked_nodes.contains_key(device_name)
    }

    pub fn is_normal_node(&self, device_name: &str) -> bool {
        self.local_normal_nodes.contains(device_name)
    }

    pub fn marked_nodes(&self) -> &HashMap<String, PacketSpaceAwareDevice> {
        &self.local_marked_nodes
    }
}

/// Splits the destination devices into neighborhoods: each grows from a destination device
/// up to two hops, and the hop budget is refilled whenever another destination is reached.
pub fn collect_neighborhoods(network: &EncodedNetwork) -> Vec<Neighborhood> {
    let mut packet_space_devices = HashMap::default();
    network
        .packet_space_by_device
        .iter()
        .for_each(|(device_name, packet_space)| {
            let device_id = network.devices.get(device_name).unwrap().device_id;
            packet_space_devices.insert(
                device_name.clone(),
                PacketSpaceAwareDevice::new(device_name.clone(), packet_space.clone(), device_id),
            );
        });
    merge_two_hop_neighborhoods(network, packet_space_devices)
}

fn merge_two_hop_neighborhoods(
    network: &EncodedNetwork,
    packet_space_devices: HashMap<String, PacketSpaceAwareDevice>,
) -> Vec<Neighborhood> {
    let mut visited: HashSet<String> = HashSet::default();
    let mut neighborhoods = Vec::new();
    let hop_limit = 2;
    for (device_name, device) in packet_space_devices.iter() {
        if visited.contains(device_name) {
            continue;
        }
        let mut neighborhood = Neighborhood::new();
        explore_neighborhood(
            network,
            &packet_space_devices,
            device,
            &mut visited,
            &mut neighborhood,
            hop_limit,
        );
        neighborhoods.push(neighborhood);
    }
    neighborhoods
}

fn explore_neighborhood(
    network: &EncodedNetwork,
    packet_space_devices: &HashMap<String, PacketSpaceAwareDevice>,
    start: &PacketSpaceAwareDevice,
    visited: &mut HashSet<String>,
    neighborhood: &mut Neighborhood,
    hop_limit: i32,
) {
    let mut frontier = vec![(start.device_name.clone(), hop_limit)];
    while let Some((device_name, remaining_hops)) = frontier.pop() {
        if visited.contains(&device_name) || remaining_hops == 0 {
            continue;
        }
        visited.insert(device_name.clone());
        if let Some(device) = packet_space_devices.get(&device_name) {
            neighborhood.add_marked_node(device.clone());
        } else {
            neighborhood.add_normal_node(device_name.clone());
        }

        let Some(ports) = network.topology.device_ports().get(&device_name) else {
            continue;
        };
        for port in ports.values() {
            let (neighbor_name, _) = port.peer();
            if visited.contains(neighbor_name) {
                continue;
            }
            let next_hops = if packet_space_devices.contains_key(neighbor_name) {
                hop_limit
            } else {
                remaining_hops - 1
            };
            frontier.push((neighbor_name.to_string(), next_hops));
        }
    }
}
