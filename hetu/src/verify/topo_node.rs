use crate::verify::announcement::Announcement;
use crate::verify::cib_tuple::CibTuple;
use crate::verify::context::Ctx;
use biodivine_lib_bdd::Bdd;
use crate::model::lec::Lec;
use crate::model::port::DevicePort;
use crate::model::{HashMap, HashSet};

/// Per-device node of the TopoNet verifier (no NP-Net neighborhoods).
pub struct TopoNode {
    name: String,
    local_cib: HashMap<String, CibTuple>,
    port_cib: HashMap<String, Vec<CibTuple>>,
}

impl TopoNode {
    pub fn new(name: String) -> Self {
        TopoNode {
            name,
            local_cib: HashMap::default(),
            port_cib: HashMap::default(),
        }
    }

    pub fn init_cib(
        &mut self,
        adj_ports: Option<&HashMap<String, DevicePort>>,
        packet_space_bdd: &Bdd,
        lecs: &[Lec],
    ) {
        if let Some(adj_ports) = adj_ports {
            for port_name in adj_ports.keys() {
                self.port_cib.insert(port_name.clone(), Vec::new());
            }
        }
        for lec in lecs {
            let intersection_bdd = packet_space_bdd.and(&lec.predicate);
            if intersection_bdd.is_false() {
                continue;
            }
            let cib_tuple = CibTuple::new(intersection_bdd, 0);
            for port in lec.forward_action.ports() {
                if let Some(tuples) = self.port_cib.get_mut(port) {
                    tuples.push(cib_tuple.clone());
                }
                self.local_cib.insert(port.clone(), cib_tuple.clone());
            }
        }
    }

    fn update_local_cib(&mut self, from_port_name: &str, announcement: &Announcement) {
        let Some(cib_tuples) = self.port_cib.get_mut(from_port_name) else {
            return;
        };
        let Some(mut cib_tuple) = cib_tuples.pop() else {
            return;
        };
        let intersection_bdd = announcement.predicate().and(cib_tuple.predicate());
        let split = intersection_bdd != *cib_tuple.predicate();
        let local = self.local_cib.get_mut(from_port_name).unwrap();
        local.set_predicate(intersection_bdd.clone());
        local.set_count(1);
        if split {
            cib_tuples.push(cib_tuple.keep_and_split(intersection_bdd, 1));
        }
    }

    /// Absorbs an announcement arriving on `port_name`; true if this node should forward further.
    pub fn count_check(
        &mut self,
        port_name: &str,
        current_ctx: &Ctx,
        edge_devices: &HashSet<String>,
    ) -> bool {
        if self.local_cib.is_empty() {
            return false;
        }
        let before = self.count1_predicate();
        self.update_local_cib(port_name, current_ctx.announcement());
        let after = self.count1_predicate();
        if after.is_none() || after == before {
            return false;
        }
        // Edge devices absorb space for the reachability check but do not forward it.
        !edge_devices.contains(&self.name)
    }

    fn count1_predicate(&self) -> Option<Bdd> {
        let mut acc: Option<Bdd> = None;
        for cib_tuple in self.local_cib.values() {
            if cib_tuple.count() == 1 {
                acc = Some(match acc {
                    None => cib_tuple.predicate().clone(),
                    Some(prev) => prev.or(cib_tuple.predicate()),
                });
            }
        }
        acc
    }

    pub fn cib_out(&self) -> Announcement {
        let mut count_predicate: HashMap<i32, Bdd> = HashMap::default();
        for cib_tuple in self.local_cib.values() {
            count_predicate
                .entry(cib_tuple.count())
                .and_modify(|acc| *acc = acc.or(cib_tuple.predicate()))
                .or_insert_with(|| cib_tuple.predicate().clone());
        }
        match count_predicate.remove(&1) {
            Some(predicate) => Announcement::new(predicate, 1),
            None => Announcement::new(count_predicate.remove(&0).unwrap(), 0),
        }
    }

    /// Reachable iff space was propagated here (count 1) and it covers the destination space.
    pub fn is_reachable(&self, dst_packet_space_bdd: &Bdd) -> bool {
        if self.local_cib.is_empty() {
            return false;
        }
        let out = self.cib_out();
        out.count() == 1 && dst_packet_space_bdd.and_not(out.predicate()).is_false()
    }
}
