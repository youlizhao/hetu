use crate::model::encode_state::EncodeStateTable;
use crate::model::lec::Lec;
use crate::model::port::SpacePort;
use crate::model::rule::Rule;
use crate::model::space;
use crate::model::{HashMap, HashSet};
use biodivine_lib_bdd::Bdd;
use serde::Deserialize;
use std::fs;
use std::sync::Arc;

/// A device: its FIB rules (until encoded), its destination prefixes if it is an edge
/// device, and after encoding the packet spaces forwarded out of each port, delivered
/// locally (`self->self`), or explicitly discarded (`NULL`).
pub struct Device {
    name: String,
    pub device_id: usize,
    rules: Vec<Rule>,
    packet_spaces: Vec<Rule>,
    port_name_to_space_id: HashMap<String, i8>,
    space_id_to_space_port: HashMap<i8, SpacePort>,
    pub forwardable_space: Bdd,
    /// `T_v`: locally delivered packet space (from `self->self` FIB rules).
    local_space: Bdd,
    /// `Z_v`: explicitly discarded packet space (from `NULL` FIB rules).
    null_space: Bdd,
    /// Per-rule effective hits, recorded only when stage 3 (rule localization) runs.
    encode_state: Option<EncodeStateTable>,
}

#[derive(Deserialize)]
struct Record {
    #[serde(alias = "forward_type")]
    action: String,
    #[serde(alias = "ip")]
    prefix: String,
    #[serde(alias = "ports")]
    nexthop_infs: Vec<String>,
    prefix_len: usize,
}

impl Device {
    pub fn new(name: String) -> Self {
        Device {
            name,
            device_id: 0,
            rules: Vec::new(),
            packet_spaces: Vec::new(),
            port_name_to_space_id: HashMap::default(),
            space_id_to_space_port: HashMap::default(),
            forwardable_space: space::empty(),
            local_space: space::empty(),
            null_space: space::empty(),
            encode_state: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reads the device's FIB file (a JSON array of rules).
    pub fn load_rules(&mut self, path: &str) {
        let contents = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("cannot read rule file {path}: {e}"));
        let records: Vec<Record> = serde_json::from_str(&contents).unwrap_or_else(|first_err| {
            let fixed = fix_missing_comma(&contents);
            serde_json::from_str(&fixed)
                .unwrap_or_else(|_| panic!("cannot parse rule file {path}: {first_err}"))
        });
        self.rules = records
            .into_iter()
            .map(|record| {
                Rule::new(
                    record.prefix_len,
                    record.prefix,
                    record.action,
                    record.nexthop_infs,
                )
            })
            .collect();
    }

    /// Longest prefix first, so rules are matched in LPM order during encoding.
    pub fn sort_rules(&mut self) {
        self.rules.sort_by(|a, b| {
            b.prefix_len()
                .cmp(&a.prefix_len())
                .then_with(|| a.ip().cmp(b.ip()))
        });
    }

    pub fn set_packet_space(&mut self, packet_space: Rule) {
        self.packet_spaces.clear();
        self.packet_spaces.push(packet_space);
    }

    pub fn add_packet_space(&mut self, packet_space: Rule) {
        self.packet_spaces.push(packet_space);
    }

    pub fn packet_space(&self) -> Option<&Rule> {
        self.packet_spaces.first()
    }

    pub fn packet_spaces(&self) -> &[Rule] {
        &self.packet_spaces
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn drop_rules(&mut self) {
        self.rules.clear();
        self.rules.shrink_to_fit();
    }

    pub fn compute_forwardable_space(&mut self, lecs: &HashSet<Lec>) {
        let items: Vec<Bdd> = lecs.iter().map(|lec| (*lec.predicate).clone()).collect();
        self.forwardable_space = space::tree_or(items, &space::empty());
    }

    /// Groups ports by predicate: ports whose LECs share one predicate get one space id.
    pub fn merge_lecs_into_ports(&mut self, lecs: HashSet<Lec>) {
        // Equal predicates share one Arc (the encoder dedups them), so pointer equality is
        // enough and avoids hashing BDD contents.
        let mut space_id_by_bdd: HashMap<*const Bdd, i8> = HashMap::default();
        let mut next_space_id = 0;

        for lec in lecs {
            let Some(port_name) = lec.forward_action.ports().first() else {
                eprintln!("LEC of device {} has no port", self.name);
                return;
            };
            let ptr = Arc::as_ptr(&lec.predicate);
            if let Some(&space_id) = space_id_by_bdd.get(&ptr) {
                self.port_name_to_space_id
                    .insert(port_name.to_string(), space_id);
                continue;
            }

            self.space_id_to_space_port.insert(
                next_space_id,
                SpacePort::new(next_space_id, Arc::clone(&lec.predicate)),
            );
            self.port_name_to_space_id
                .insert(port_name.to_string(), next_space_id);
            space_id_by_bdd.insert(ptr, next_space_id);
            next_space_id += 1;
        }
    }

    pub fn has_port_space(&self, port_name: &str) -> bool {
        self.port_name_to_space_id.contains_key(port_name)
    }

    /// Packet space forwarded out of `port_name` (panics if the port forwards nothing).
    pub fn port_space(&self, port_name: &str) -> &Bdd {
        self.space_port(port_name).space()
    }

    pub fn port_space_id(&self, port_name: &str) -> i8 {
        *self.port_name_to_space_id.get(port_name).unwrap()
    }

    /// Every port that forwards something, with its packet space.
    pub fn port_spaces(&self) -> impl Iterator<Item = (&String, &Arc<Bdd>)> {
        self.port_name_to_space_id
            .iter()
            .map(|(port_name, space_id)| {
                (port_name, self.space_id_to_space_port[space_id].space_arc())
            })
    }

    fn space_port(&self, port_name: &str) -> &SpacePort {
        let space_id = self.port_name_to_space_id.get(port_name).unwrap();
        self.space_id_to_space_port.get(space_id).unwrap()
    }

    pub fn set_local_space(&mut self, space: Bdd) {
        self.local_space = space;
    }

    pub fn local_space(&self) -> &Bdd {
        &self.local_space
    }

    pub fn set_null_space(&mut self, space: Bdd) {
        self.null_space = space;
    }

    pub fn null_space(&self) -> &Bdd {
        &self.null_space
    }

    pub fn set_encode_state(&mut self, table: EncodeStateTable) {
        self.encode_state = Some(table);
    }

    pub fn encode_state(&self) -> Option<&EncodeStateTable> {
        self.encode_state.as_ref()
    }
}

/// Repairs malformed FIB exports where `"nexthop_infs": []` is followed by another JSON
/// key without a separating comma (seen on some production `NULL`-route dumps).
fn fix_missing_comma(contents: &str) -> String {
    let key = "\"nexthop_infs\": []";
    let mut out = String::with_capacity(contents.len() + 1024);
    let mut rest = contents;
    while let Some(i) = rest.find(key) {
        let end = i + key.len();
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        if rest.trim_start().starts_with('"') {
            out.push(',');
        }
    }
    out.push_str(rest);
    out
}
