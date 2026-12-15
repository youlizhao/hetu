//! Reading a dataset directory: `topology.json`, `edge_devices`, `packet_space.json` and
//! `routes/` (one FIB file per device). See `datasets/input_format.md`.

use crate::model::device::Device;
use crate::model::rule::Rule;
use crate::model::topology::Topology;
use crate::model::{HashMap, HashSet};
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::net::IpAddr;

/// A destination prefix owned by a device.
#[derive(Debug, Deserialize)]
pub struct PacketSpaceEntry {
    pub prefix: String,
    pub prefix_len: usize,
    pub host_name: String,
}

#[derive(Debug, Deserialize)]
struct SubNet {
    prefix: IpAddr,
    prefix_len: u8,
}

/// Size of the route files, measured without parsing them.
#[derive(Debug, Clone, Copy)]
pub struct RuleEstimate {
    /// Number of `"prefix_len"` keys, i.e. the number of rules.
    pub rules: usize,
    pub lines: usize,
    /// Total size of the route files.
    pub bytes: u64,
}

pub struct Dataset {
    dir: String,
}

impl Dataset {
    pub fn new(dir: &str) -> Self {
        Dataset {
            dir: dir.trim_end_matches('/').to_string(),
        }
    }

    pub fn dir(&self) -> &str {
        &self.dir
    }

    pub fn path(&self, relative: &str) -> String {
        format!("{}/{}", self.dir, relative)
    }

    pub fn routes_dir(&self) -> String {
        self.path("routes")
    }

    pub fn load_edge_devices(&self) -> HashSet<String> {
        let path = self.path("edge_devices");
        let file = File::open(&path).unwrap_or_else(|e| panic!("cannot open {path}: {e}"));
        BufReader::new(file)
            .lines()
            .map(|line| line.unwrap())
            .collect()
    }

    pub fn load_topology(&self) -> Topology {
        Topology::load(&self.path("topology.json"))
    }

    /// Device names = file names under `routes/`.
    pub fn route_device_names(&self) -> Vec<String> {
        let routes_dir = self.routes_dir();
        fs::read_dir(&routes_dir)
            .unwrap_or_else(|e| panic!("cannot read {routes_dir}: {e}"))
            .map(|entry| {
                entry
                    .expect("cannot read directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    /// Every device without its rules (rules are loaded per device while encoding).
    pub fn load_device_shells(&self) -> HashMap<String, Device> {
        self.route_device_names()
            .into_par_iter()
            .map(|device_name| (device_name.clone(), Device::new(device_name)))
            .collect()
    }

    /// `packet_space.json`: either a list of `{prefix, prefix_len, host_name}` or a map from
    /// host name to a list of `{prefix, prefix_len}`.
    pub fn load_packet_spaces(&self) -> Vec<PacketSpaceEntry> {
        let path = self.path("packet_space.json");
        let contents =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        let json: Value =
            serde_json::from_str(&contents).unwrap_or_else(|e| panic!("cannot parse {path}: {e}"));
        match json {
            Value::Array(entries) => serde_json::from_value(Value::Array(entries))
                .unwrap_or_else(|e| panic!("cannot parse {path}: {e}")),
            Value::Object(by_host) => {
                let subnets_by_host: HashMap<String, Vec<SubNet>> =
                    serde_json::from_value(Value::Object(by_host))
                        .unwrap_or_else(|e| panic!("cannot parse {path}: {e}"));
                let mut entries = Vec::new();
                for (host_name, subnets) in subnets_by_host {
                    for subnet in subnets {
                        entries.push(PacketSpaceEntry {
                            prefix: subnet.prefix.to_string(),
                            prefix_len: subnet.prefix_len as usize,
                            host_name: host_name.clone(),
                        });
                    }
                }
                entries
            }
            _ => Vec::new(),
        }
    }

    /// Counts rules by scanning the route files for `"prefix_len"` keys, so cache sizes can
    /// be set without parsing every file first.
    pub fn estimate_total_rules(&self) -> RuleEstimate {
        let routes_dir = self.routes_dir();
        let paths: Vec<_> = fs::read_dir(&routes_dir)
            .unwrap_or_else(|e| panic!("cannot read {routes_dir}: {e}"))
            .map(|e| e.expect("cannot read directory entry").path())
            .filter(|p| p.is_file())
            .collect();
        let parts: Vec<(usize, usize, u64)> = paths
            .into_par_iter()
            .map(|path| {
                let file = File::open(&path).expect("cannot open route file");
                // SAFETY: the route files are not modified while they are mapped.
                let mmap = unsafe { memmap2::Mmap::map(&file).expect("cannot map route file") };
                let rules = count_needle(&mmap, br#""prefix_len""#);
                let newlines = mmap.iter().filter(|&&b| b == b'\n').count();
                let lines = if mmap.is_empty() {
                    0
                } else {
                    newlines + usize::from(!mmap.ends_with(b"\n"))
                };
                (rules, lines, mmap.len() as u64)
            })
            .collect();
        let rules: usize = parts.iter().map(|p| p.0).sum();
        let lines: usize = parts.iter().map(|p| p.1).sum();
        let bytes: u64 = parts.iter().map(|p| p.2).sum();
        // Pretty-printed FIB dumps take about 8 lines per rule; used if the key is missing.
        let rules = if rules == 0 && lines > 0 {
            (lines / 8).max(1)
        } else {
            rules
        };
        RuleEstimate {
            rules,
            lines,
            bytes,
        }
    }
}

/// Attaches each destination prefix to its device and returns the longest common string
/// prefix of all destination prefixes (rules outside it cannot match any destination).
pub fn attach_packet_spaces(
    devices: &mut HashMap<String, Device>,
    entries: Vec<PacketSpaceEntry>,
) -> String {
    let mut prefixes = Vec::new();
    for entry in entries {
        prefixes.push(entry.prefix.clone());
        let packet_space = Rule::new_for_packet_space(entry.prefix_len, entry.prefix);
        if let Some(device) = devices.get_mut(&entry.host_name) {
            device.add_packet_space(packet_space);
        } else {
            println!("Failed to find packet space device: {:?}", entry.host_name);
        }
    }
    longest_common_prefix(&prefixes)
}

fn longest_common_prefix(prefixes: &[String]) -> String {
    if prefixes.is_empty() {
        return String::new();
    }
    let mut prefix = prefixes[0].clone();
    for other in prefixes.iter().skip(1) {
        let mut shared = String::new();
        for (left, right) in prefix.chars().zip(other.chars()) {
            if left == right {
                shared.push(left);
            } else {
                break;
            }
        }
        prefix = shared;
        if prefix.is_empty() {
            break;
        }
    }
    prefix
}

fn count_needle(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    let mut n = 0;
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            n += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    n
}
