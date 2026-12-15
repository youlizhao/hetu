//! BDD encoding of packet spaces. One BDD variable per header bit; every BDD in a run is
//! built over the same variable set, initialised once with [`init`].

use biodivine_lib_bdd::{
    Bdd, BddPartialValuation, BddVariable, BddVariableSet, BddVariableSetBuilder,
};
use once_cell::sync::OnceCell;
use std::net::{IpAddr, Ipv4Addr};

static IP_BITS_LEN: OnceCell<usize> = OnceCell::new();
static IP_BIT_VARIABLES: OnceCell<Vec<BddVariable>> = OnceCell::new();
static VARIABLE_SET: OnceCell<BddVariableSet> = OnceCell::new();

/// Creates the variable set (`x1` .. `x{ip_bits_len}`). Later calls are no-ops.
pub fn init(ip_bits_len: usize) {
    let _ = IP_BITS_LEN.set(ip_bits_len);
    let mut variable_builder = BddVariableSetBuilder::new();
    let mut ip_bit_variables = Vec::new();
    for i in 0..ip_bits_len {
        let var = variable_builder.make_variable(&format!("x{}", i + 1));
        ip_bit_variables.push(var);
    }
    let _ = IP_BIT_VARIABLES.set(ip_bit_variables);
    let _ = VARIABLE_SET.set(variable_builder.build());
}

fn variables() -> &'static [BddVariable] {
    IP_BIT_VARIABLES.get().expect("space::init not called")
}

fn variable_set() -> &'static BddVariableSet {
    VARIABLE_SET.get().expect("space::init not called")
}

/// The empty packet space (`⊥`).
pub fn empty() -> Bdd {
    variable_set().mk_false()
}

/// The full packet space (`⊤`).
pub fn full() -> Bdd {
    variable_set().mk_true()
}

/// Balanced pairwise OR of `items` in O(k log k) BDD merges, avoiding linear blowup.
pub fn tree_or(mut items: Vec<Bdd>, false_bdd: &Bdd) -> Bdd {
    if items.is_empty() {
        return false_bdd.clone();
    }
    while items.len() > 1 {
        let mut next = Vec::with_capacity(items.len().div_ceil(2));
        let mut it = items.into_iter();
        while let Some(a) = it.next() {
            if let Some(b) = it.next() {
                next.push(a.or(&b));
            } else {
                next.push(a);
            }
        }
        items = next;
    }
    items.into_iter().next().unwrap()
}

/// Number of IPv4 addresses represented by `bdd` (exact for predicates over the 32 IPv4 bits).
pub fn ipv4_count(bdd: &Bdd) -> u64 {
    if bdd.is_false() {
        return 0;
    }
    let ip_bits_len = *IP_BITS_LEN.get().expect("space::init not called");
    let extra_bits = ip_bits_len.saturating_sub(32) as i32;
    (bdd.cardinality() / 2f64.powi(extra_bits)).round() as u64
}

/// Extracts one concrete IPv4 address from a non-empty packet-space BDD.
pub fn format_ipv4_witness(bdd: &Bdd) -> Option<String> {
    let val = bdd.sat_witness()?;
    let vars = variables();
    let ip_bits_len = *IP_BITS_LEN.get().expect("space::init not called");
    if ip_bits_len < 32 {
        return None;
    }
    let mut addr: u32 = 0;
    for i in 0..32 {
        if val.value(vars[ip_bits_len - 1 - i]) {
            addr |= 1u32 << (31 - i);
        }
    }
    Some(Ipv4Addr::from(addr).to_string())
}

fn conjunctive(values: &[(BddVariable, bool)]) -> Bdd {
    variable_set().mk_conjunctive_clause(&BddPartialValuation::from_values(values))
}

fn ip_bits(ip_address: &str) -> Vec<bool> {
    let octets = match ip_address.parse::<IpAddr>().unwrap() {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    };
    octets
        .iter()
        .flat_map(|&octet| (0..8).rev().map(move |i| (octet & (1 << i)) != 0))
        .collect()
}

/// The packet space matched by `ip_address/prefix_length`.
pub fn prefix(ip_address: &str, prefix_length: usize) -> Bdd {
    let ip_bits_len = *IP_BITS_LEN.get().expect("space::init not called");
    if prefix_length == 0 {
        return variable_set().mk_true();
    }
    let ip_bits = ip_bits(ip_address);
    let start = ip_bits_len.saturating_sub(prefix_length.min(ip_bits_len));
    let values: Vec<_> = variables()[start..ip_bits_len]
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &var)| (var, ip_bits[i]))
        .collect();
    conjunctive(&values)
}

/// Packets tagged with source device `src_device_id` (low 16 header bits; used by forward
/// traversal).
pub fn src_device(src_device_id: usize) -> Bdd {
    let device_bits: Vec<bool> = (0..16)
        .rev()
        .map(|i| (src_device_id & (1 << i)) != 0)
        .collect();
    let values: Vec<_> = variables()[0..16]
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &var)| (var, device_bits[i]))
        .collect();
    conjunctive(&values)
}
