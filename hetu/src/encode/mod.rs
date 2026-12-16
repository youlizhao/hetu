//! Encoding: turns every device's FIB into per-port packet-space predicates.
//!
//! Encoders sharing this driver:
//! - [`npbdd`]: NP-BDD, with the global predicate table and layered caches (HeTu);
//! - [`plain`]: direct BDD operations on every rule (HeTu w/o NP-BDD);
//! - [`full_space`]: O(R log R) full-header-space LPM encoder used by Stage 2 Algorithm S5.

pub mod full_space;
pub mod npbdd;
pub mod plain;

use biodivine_lib_bdd::Bdd;
use crate::model::dataset::{attach_packet_spaces, Dataset};
use crate::model::device::Device;
use crate::model::metrics::purge_allocator;
use crate::model::port::DevicePort;
use crate::model::topology::Topology;
use crate::model::{space, HashMap, HashSet};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which encoder to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeMode {
    NpBdd,
    Plain,
}

/// Options of one encoding run.
#[derive(Clone, Debug)]
pub struct EncodeOptions {
    pub mode: EncodeMode,
    /// Encode the full IPv4 header space (no endpoint-prefix pruning), preserving `NULL`
    /// discards (`Z_v`) and `self->self` local deliveries (`T_v`) for Algorithm S5.
    pub full_space: bool,
    /// Record each rule's effective hit for stage 3 rule localization.
    pub record_rule_hits: bool,
    /// Print a progress line every 30 s.
    pub progress: bool,
}

/// The encoded network that verification works on.
pub struct EncodedNetwork {
    pub topology: Arc<Topology>,
    pub devices: Arc<HashMap<String, Arc<Device>>>,
    pub edge_devices: HashSet<String>,
    /// Destination packet space of every edge device that owns one.
    pub packet_space_by_device: Arc<HashMap<String, Bdd>>,
    /// Union of all destination packet spaces (`H_EP`).
    pub all_space: Option<Bdd>,
}

/// What an encoder does with one device: build its port predicates from its sorted rules.
pub(crate) struct DeviceContext<'a> {
    pub ports_by_device: &'a HashMap<String, HashMap<String, DevicePort>>,
    pub common_prefix: &'a str,
    pub all_space: &'a Bdd,
    pub all_space_id: u32,
    pub false_bdd: &'a Bdd,
    pub record_rule_hits: bool,
}

/// Loads `dataset` and encodes it; also returns the number of rules. `on_estimate(rules, route_bytes)`
/// is called once the route files have been sized and before any rule is encoded (the NP-BDD
/// caches are sized there).
pub fn encode_dataset(
    dataset: &Dataset,
    options: &EncodeOptions,
    on_estimate: impl FnOnce(usize, u64),
) -> (EncodedNetwork, usize) {
    let edge_devices = dataset.load_edge_devices();
    let topology = Arc::new(dataset.load_topology());
    let estimate = dataset.estimate_total_rules();
    println!(
        "Estimated rules (route files, no JSON parse): {}",
        estimate.rules
    );
    on_estimate(estimate.rules.max(1), estimate.bytes);

    let packet_spaces = dataset.load_packet_spaces();
    // Rules are streamed: each device's rule file is read right before the device is
    // encoded, and the rules are dropped once it is done.
    let mut devices = dataset.load_device_shells();
    purge_allocator();

    let common_prefix = attach_packet_spaces(&mut devices, packet_spaces);
    let (packet_space_by_device, all_space) = encode_packet_spaces(&devices, &edge_devices);
    let false_bdd = space::empty();
    let all_space_ref = match all_space.as_ref() {
        Some(s) => s,
        None if options.full_space => &false_bdd,
        None => panic!("no destination packet space"),
    };
    let all_space_id = match options.mode {
        EncodeMode::NpBdd => crate::np_bdd::BddTable::insert_pinned(all_space_ref.clone()),
        EncodeMode::Plain => 0,
    };
    let ctx = DeviceContext {
        ports_by_device: topology.device_ports(),
        common_prefix: &common_prefix,
        all_space: all_space_ref,
        all_space_id,
        false_bdd: &false_bdd,
        record_rule_hits: options.record_rule_hits,
    };
    let encode_one = |name: &str, device: &mut Device| {
        if options.full_space {
            full_space::encode_device_rules(name, device, &ctx, options.mode);
        } else {
            match options.mode {
                EncodeMode::NpBdd => npbdd::encode_device_rules(name, device, &ctx),
                EncodeMode::Plain => plain::encode_device_rules(name, device, &ctx),
            }
        }
    };

    let routes_dir = dataset.routes_dir();
    let total_rules = AtomicU64::new(0);
    with_progress(options.progress, devices.len(), |done| {
        devices.par_iter_mut().for_each(|(name, device)| {
            device.load_rules(&format!("{}/{}", routes_dir, name));
            device.sort_rules();
            let dev_rules: u64 = device
                .rules()
                .iter()
                .map(|r| r.forward_action().ports().len().max(1) as u64)
                .sum();
            total_rules.fetch_add(dev_rules, Ordering::Relaxed);
            encode_one(name, device);
            device.drop_rules();
            done.fetch_add(1, Ordering::Relaxed);
        });
    });
    let rules = total_rules.into_inner() as usize;
    assign_device_ids(&mut devices);

    let devices: HashMap<String, Arc<Device>> = devices
        .into_iter()
        .map(|(name, device)| (name, Arc::new(device)))
        .collect();
    if options.mode == EncodeMode::NpBdd {
        crate::np_bdd::BddTable::release_post_encode();
        crate::np_bdd::LayerCache::release_post_encode();
    }
    purge_allocator();

    let network = EncodedNetwork {
        topology,
        devices: Arc::new(devices),
        edge_devices,
        packet_space_by_device: Arc::new(packet_space_by_device),
        all_space,
    };
    (network, rules)
}

/// Destination packet space of each edge device, and their union.
fn encode_packet_spaces(
    devices: &HashMap<String, Device>,
    edge_devices: &HashSet<String>,
) -> (HashMap<String, Bdd>, Option<Bdd>) {
    let false_bdd = space::empty();
    let packet_space_by_device: HashMap<String, Bdd> = edge_devices
        .par_iter()
        .filter_map(|device_name| {
            let device = devices
                .get(device_name)
                .unwrap_or_else(|| panic!("Failed to find device with name: {}", device_name));
            let spaces = device.packet_spaces();
            if spaces.is_empty() {
                return None;
            }
            let bdds: Vec<Bdd> = spaces
                .iter()
                .map(|r| space::prefix(r.ip(), r.prefix_len()))
                .collect();
            Some((device_name.clone(), space::tree_or(bdds, &false_bdd)))
        })
        .collect();

    let all_space = if packet_space_by_device.is_empty() {
        None
    } else {
        let items: Vec<Bdd> = packet_space_by_device.values().cloned().collect();
        Some(space::tree_or(items, &false_bdd))
    };
    (packet_space_by_device, all_space)
}

fn assign_device_ids(devices: &mut HashMap<String, Device>) {
    for (device_id, (_, device)) in devices.iter_mut().enumerate() {
        device.device_id = device_id;
    }
}

/// Runs `work`; with `enabled`, a reporter thread prints how many devices are done every
/// 30 s. The reporter parks between reports and is woken when the work ends, so it does not
/// delay the encoding.
fn with_progress(enabled: bool, total: usize, work: impl FnOnce(&AtomicUsize) + Send) {
    let done = AtomicUsize::new(0);
    if !enabled {
        work(&done);
        return;
    }
    let finished = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reporter = scope.spawn(|| {
            let start = Instant::now();
            let mut next = Duration::from_secs(30);
            loop {
                let elapsed = start.elapsed();
                if elapsed < next {
                    std::thread::park_timeout(next - elapsed);
                }
                if finished.load(Ordering::Acquire) {
                    break;
                }
                if start.elapsed() >= next {
                    next += Duration::from_secs(30);
                    println!(
                        "[encode] devices {}/{} {}",
                        done.load(Ordering::Relaxed),
                        total,
                        crate::np_bdd::BddTable::progress()
                    );
                }
            }
        });
        work(&done);
        finished.store(true, Ordering::Release);
        reporter.thread().unpark();
    });
    println!("[encode done] devices {}/{}", total, total);
}
