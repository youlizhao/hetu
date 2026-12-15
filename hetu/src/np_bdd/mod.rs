//! NP-BDD: network-level memoization of BDD operations for data-plane encoding.
//!
//! Every BDD gets an id in a global predicate table ([`BddTable`]); rule encoding goes
//! through three cache layers keyed by those ids ([`LayerCache`]), each behind an adaptive
//! gate ([`gate`]) that turns a cache off while caching costs more than it saves.

pub mod cache;
pub mod gate;
pub mod layer_cache;
pub mod table;

pub use layer_cache::{configure_bounds, CacheBounds, LayerCache, DEFAULT_BOUNDS};
pub use table::{set_table_config, BddTable, Kind, TableConfig};
