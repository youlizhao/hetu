use biodivine_lib_bdd::*;
use dashmap::DashMap;
use once_cell::sync::OnceCell;
use std::net::IpAddr;
use std::sync::Arc;

static IP_BITS_LEN: OnceCell<usize> = OnceCell::new();
static IP_BIT_VARIABLES: OnceCell<Arc<Vec<BddVariable>>> = OnceCell::new();
static VARIABLE_SET: OnceCell<Arc<BddVariableSet>> = OnceCell::new();
static PREFIX_CACHE: OnceCell<Arc<DashMap<String, Bdd>>> = OnceCell::new();

pub struct BDD;
impl BDD {
    pub fn init(ip_bits_len: usize) {
        Engine::init(ip_bits_len);
        if PREFIX_CACHE.get().is_none() {
            let _ = PREFIX_CACHE.set(Arc::new(DashMap::new()));
        } else {
            PREFIX_CACHE.get().unwrap().clear();
        }
    }

    pub fn shared_variable_set() -> Arc<BddVariableSet> {
        Engine::shared_variable_set()
    }

    pub fn shared_ip_variables() -> Arc<Vec<BddVariable>> {
        Engine::shared_ip_variables()
    }

    pub fn make_none_space_bdd() -> Bdd {
        Engine::variable_set().mk_false()
    }

    pub fn make_all_space_bdd() -> Bdd {
        Engine::variable_set().mk_true()
    }

    pub fn make_prefix_bdd(ip_address: &str, prefix_length: usize) -> Bdd {
        let key = format!("{}/{}", ip_address, prefix_length);
        let cache = PREFIX_CACHE.get().expect("BDD not initialized").clone();
        if let Some(cached) = cache.get(&key) {
            return cached.clone();
        }
        let bdd = Engine::encode_dst_ip_prefix_clause(ip_address, prefix_length);
        cache.insert(key, bdd.clone());
        bdd
    }

    pub fn and(a: &Bdd, b: &Bdd) -> Bdd {
        a.and(b)
    }

    pub fn or(a: &Bdd, b: &Bdd) -> Bdd {
        a.or(b)
    }

    pub fn not(a: &Bdd) -> Bdd {
        a.not()
    }
}

struct Engine;
impl Engine {
    fn init(ip_bits_len: usize) {
        let _ = IP_BITS_LEN.set(ip_bits_len);
        let mut variable_builder = BddVariableSetBuilder::new();
        let mut ip_bit_variables = Vec::new();
        for i in 0..ip_bits_len {
            let var_name = format!("x{}", i + 1);
            let var = variable_builder.make_variable(&var_name);
            ip_bit_variables.push(var);
        }
        let variable_set = Arc::new(variable_builder.build());
        let _ = IP_BIT_VARIABLES.set(Arc::new(ip_bit_variables));
        let _ = VARIABLE_SET.set(variable_set);
    }

    fn ip_bits_len() -> usize {
        *IP_BITS_LEN.get().expect("IP_BITS_LEN not initialized")
    }

    fn ip_bit_variables() -> &'static [BddVariable] {
        IP_BIT_VARIABLES
            .get()
            .expect("IP_BIT_VARIABLES not initialized")
    }

    fn shared_variable_set() -> Arc<BddVariableSet> {
        Arc::clone(VARIABLE_SET.get().expect("VARIABLE_SET not initialized"))
    }

    fn shared_ip_variables() -> Arc<Vec<BddVariable>> {
        Arc::clone(
            IP_BIT_VARIABLES
                .get()
                .expect("IP_BIT_VARIABLES not initialized"),
        )
    }

    fn variable_set() -> &'static BddVariableSet {
        VARIABLE_SET.get().expect("VARIABLE_SET not initialized")
    }

    fn encode_dst_ip_prefix_clause(ip_address: &str, prefix_length: usize) -> Bdd {
        let ip_bits_len = Self::ip_bits_len();
        let variables = Self::ip_bit_variables();
        let variable_set = Self::variable_set();
        if prefix_length == 0 {
            return variable_set.mk_true();
        }
        let ip_addr: IpAddr = ip_address.parse().unwrap();
        let ip_bits: Vec<bool> = match ip_addr {
            IpAddr::V4(ipv4) => ipv4
                .octets()
                .iter()
                .flat_map(|&octet| (0..8).rev().map(move |i| (octet & (1 << i)) != 0))
                .collect(),
            IpAddr::V6(ipv6) => ipv6
                .octets()
                .iter()
                .flat_map(|&octet| (0..8).rev().map(move |i| (octet & (1 << i)) != 0))
                .collect(),
        };
        let effective_prefix_len = prefix_length.min(ip_bits_len);
        let mut values = Vec::new();
        let start = ip_bits_len.saturating_sub(effective_prefix_len);
        let range_variables = &variables[start..ip_bits_len];
        for (i, &var) in range_variables.iter().rev().enumerate() {
            values.push((var, ip_bits[i]));
        }
        let clause = BddPartialValuation::from_values(&values);
        variable_set.mk_conjunctive_clause(&clause)
    }
}
