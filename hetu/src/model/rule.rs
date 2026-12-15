use crate::model::forward_action::ForwardAction;

/// One FIB rule: destination prefix and forwarding action.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Rule {
    forward_action: ForwardAction,
    prefix_len: usize,
    ip: String,
}

impl Rule {
    pub fn new(prefix_len: usize, ip: String, forward_type: String, ports: Vec<String>) -> Self {
        Rule {
            forward_action: ForwardAction::new(forward_type, ports),
            prefix_len,
            ip,
        }
    }

    /// A destination prefix owned by an edge device (no forwarding action).
    pub fn new_for_packet_space(prefix_len: usize, ip: String) -> Self {
        Rule {
            forward_action: ForwardAction::new("packet_space".to_string(), Vec::new()),
            prefix_len,
            ip,
        }
    }

    pub fn prefix_len(&self) -> usize {
        self.prefix_len
    }

    pub fn ip(&self) -> &str {
        &self.ip
    }

    /// `ip/prefix_len`.
    pub fn name(&self) -> String {
        format!("{}/{}", self.ip, self.prefix_len)
    }

    pub fn forward_action(&self) -> &ForwardAction {
        &self.forward_action
    }
}
