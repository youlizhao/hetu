use crate::model::forward_action::ForwardAction;
use biodivine_lib_bdd::Bdd;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Local equivalence class: the packets a device forwards with one action.
#[derive(Clone)]
pub struct Lec {
    pub forward_action: ForwardAction,
    /// Shared with the encoder's predicate table (zero-copy hand-off).
    pub predicate: Arc<Bdd>,
}

impl Lec {
    pub fn new(forward_action: ForwardAction, predicate: Arc<Bdd>) -> Self {
        Lec {
            forward_action,
            predicate,
        }
    }
}

impl Hash for Lec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.forward_action.hash(state);
        // Hash the BDD content, not the pointer.
        (*self.predicate).hash(state);
    }
}

impl PartialEq for Lec {
    fn eq(&self, other: &Self) -> bool {
        self.forward_action == other.forward_action && *self.predicate == *other.predicate
    }
}

impl Eq for Lec {}
