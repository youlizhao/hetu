//! Verification: all-pair reachability between edge devices on the encoded network.
//!
//! - [`npnet`]: NP-Net, which verifies every neighborhood of destination devices with one
//!   backward traversal (HeTu);
//! - [`toponet`]: plain TopoNet-style backward propagation, one flood per destination
//!   (HeTu w/o NP-Net).

pub mod announcement;
pub mod cib_tuple;
pub mod context;
pub mod neighborhood;
pub mod npnet;
pub mod topo_node;
pub mod toponet;

use crate::encode::EncodedNetwork;
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Which verifier to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyMode {
    NpNet,
    TopoNet,
}

/// Reachable / unreachable (source, destination) pairs found so far.
pub(crate) static REACHABLE: AtomicUsize = AtomicUsize::new(0);
pub(crate) static UNREACHABLE: AtomicUsize = AtomicUsize::new(0);

/// Unreachable pairs toward the watched destinations, recorded only for stage 3.
struct UnreachableLog {
    dsts: HashSet<String>,
    pairs: HashSet<(String, String)>,
}

static UNREACHABLE_LOG: Mutex<Option<UnreachableLog>> = Mutex::new(None);

/// Records every unreachable (source, destination) pair toward `dsts` during the next
/// [`verify_reachability`] run; read them back with [`take_unreachable_pairs`].
pub fn watch_unreachable_pairs(dsts: HashSet<String>) {
    *UNREACHABLE_LOG.lock().unwrap() = Some(UnreachableLog {
        dsts,
        pairs: HashSet::new(),
    });
}

/// The recorded unreachable pairs (empty if nothing was watched); stops recording.
pub fn take_unreachable_pairs() -> HashSet<(String, String)> {
    UNREACHABLE_LOG
        .lock()
        .unwrap()
        .take()
        .map(|log| log.pairs)
        .unwrap_or_default()
}

pub(crate) fn record_unreachable(src: &str, dst: &str) {
    if let Some(log) = UNREACHABLE_LOG.lock().unwrap().as_mut() {
        if log.dsts.contains(dst) {
            log.pairs.insert((src.to_string(), dst.to_string()));
        }
    }
}

/// Result of one verification run.
#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyResult {
    pub reachable: usize,
    pub unreachable: usize,
}

/// Checks reachability between every pair of edge devices.
pub fn verify_reachability(network: &EncodedNetwork, mode: VerifyMode) -> VerifyResult {
    REACHABLE.store(0, Ordering::SeqCst);
    UNREACHABLE.store(0, Ordering::SeqCst);
    match mode {
        VerifyMode::NpNet => {
            neighborhood::collect_neighborhoods(network)
                .into_par_iter()
                .for_each(|neighborhood| {
                    let mut npnet = npnet::NpNet::new(network, neighborhood);
                    npnet.iterative_traversal(
                        npnet::TraversalType::Backward,
                        npnet::InvariantType::Reachability,
                    );
                    npnet.check_reachability(&network.edge_devices, npnet::TraversalType::Backward);
                });
        }
        VerifyMode::TopoNet => {
            let device_lecs = toponet::device_lecs(network);
            let dst_names: Vec<&String> = network.edge_devices.iter().collect();
            dst_names.par_iter().for_each(|dst_name| {
                toponet::verify_toward(network, dst_name, &device_lecs);
            });
        }
    }
    VerifyResult {
        reachable: REACHABLE.load(Ordering::SeqCst),
        unreachable: UNREACHABLE.load(Ordering::SeqCst),
    }
}
