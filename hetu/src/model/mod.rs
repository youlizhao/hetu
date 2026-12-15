//! Data loading and network model shared by every HeTu variant: topology, devices and their FIB rules,
//! the BDD encoding of packet spaces, dataset loading and the result CSV.

pub mod dataset;
pub mod device;
pub mod encode_state;
pub mod forward_action;
pub mod lec;
pub mod metrics;
pub mod port;
pub mod rule;
pub mod space;
pub mod topology;

pub use std::collections::{HashMap, HashSet};
