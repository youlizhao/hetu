use std::fmt;

/// What a rule does with matching packets: an action type and the output ports.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ForwardAction {
    forward_type: String,
    ports: Vec<String>,
}

impl ForwardAction {
    pub fn new(forward_type: String, ports: Vec<String>) -> Self {
        ForwardAction {
            forward_type,
            ports,
        }
    }

    pub fn forward_type(&self) -> &str {
        &self.forward_type
    }

    pub fn ports(&self) -> &[String] {
        &self.ports
    }
}

impl fmt::Display for ForwardAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:?}", self.forward_type, self.ports)
    }
}
