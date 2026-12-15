use crate::model::port::DevicePort;
use crate::model::HashMap;
use dashmap::DashMap;
use rayon::prelude::*;
use serde::Deserialize;
use std::fs;

#[derive(Debug, Deserialize)]
struct Link {
    src_node: String,
    src_port: String,
    dst_node: String,
    dst_port: String,
}

/// The physical topology: for every device, its ports and their peers. Links are
/// bidirectional.
#[derive(Default)]
pub struct Topology {
    ports_by_device: HashMap<String, HashMap<String, DevicePort>>,
}

impl Topology {
    pub fn new() -> Topology {
        Topology::default()
    }

    /// Reads `topology.json` (a JSON array of links).
    pub fn load(path: &str) -> Topology {
        let content =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        let links: Vec<Link> =
            serde_json::from_str(&content).unwrap_or_else(|e| panic!("cannot parse {path}: {e}"));
        Topology {
            ports_by_device: Self::build_ports(&links),
        }
    }

    /// device name -> port name -> port.
    pub fn device_ports(&self) -> &HashMap<String, HashMap<String, DevicePort>> {
        &self.ports_by_device
    }

    fn build_ports(links: &[Link]) -> HashMap<String, HashMap<String, DevicePort>> {
        let ports: DashMap<String, HashMap<String, DevicePort>> = DashMap::default();
        links.par_iter().for_each(|link| {
            Self::add_endpoint(
                &ports,
                &link.src_node,
                &link.src_port,
                &link.dst_node,
                &link.dst_port,
            );
            Self::add_endpoint(
                &ports,
                &link.dst_node,
                &link.dst_port,
                &link.src_node,
                &link.src_port,
            );
        });
        ports.into_iter().collect()
    }

    fn add_endpoint(
        ports: &DashMap<String, HashMap<String, DevicePort>>,
        device: &str,
        port: &str,
        peer_device: &str,
        peer_port: &str,
    ) {
        ports.entry(device.to_string()).or_default().insert(
            port.to_string(),
            DevicePort::new(
                port.to_string(),
                peer_device.to_string(),
                peer_port.to_string(),
            ),
        );
    }
}
