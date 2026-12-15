use biodivine_lib_bdd::Bdd;
use std::sync::Arc;

/// A device port and the port it is linked to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DevicePort {
    port_name: String,
    peer_device: String,
    peer_port: String,
}

impl DevicePort {
    pub fn new(port_name: String, peer_device: String, peer_port: String) -> DevicePort {
        DevicePort {
            port_name,
            peer_device,
            peer_port,
        }
    }

    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    pub fn peer_device(&self) -> &str {
        &self.peer_device
    }

    pub fn peer_port(&self) -> &str {
        &self.peer_port
    }

    /// (peer device, peer port).
    pub fn peer(&self) -> (&str, &str) {
        (&self.peer_device, &self.peer_port)
    }
}

/// The packet space a device forwards out of a group of ports with the same predicate.
#[derive(Debug, Clone)]
pub struct SpacePort {
    space_id: i8,
    /// Shared with the encoder's predicate table, so creating a port copies no BDD.
    space: Arc<Bdd>,
}

impl SpacePort {
    pub fn new(space_id: i8, space: Arc<Bdd>) -> SpacePort {
        SpacePort { space_id, space }
    }

    pub fn space_id(&self) -> i8 {
        self.space_id
    }

    pub fn space(&self) -> &Bdd {
        &self.space
    }

    pub fn space_arc(&self) -> &Arc<Bdd> {
        &self.space
    }
}
