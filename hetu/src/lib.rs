//! HeTu: all-pair reachability, blackhole / loop detection, and path tracing with rule
//! localization on one encoding.
//!
//! The three programs combine one encoder with one verifier:
//!
//! | program         | encoder          | verifier          |
//! |-----------------|------------------|-------------------|
//! | `hetu`          | `encode::npbdd`  | `verify::npnet`   |
//! | `hetu-wo-npbdd` | `encode::plain`  | `verify::npnet`   |
//! | `hetu-wo-npnet` | `encode::npbdd`  | `verify::toponet` |
//!
//! Environment switches select what runs after encoding (see [`runner`]): `HETU_REACH`
//! (default on) = reachability ([`verify`]), `HETU_DETECT` = blackhole / loop detection
//! ([`detect`]), `HETU_LOCATE` = path tracing and rule localization ([`locate`]), which
//! requires `HETU_DETECT=1`.

pub mod config;
pub mod model;
pub mod detect;
pub mod encode;
pub mod locate;
pub mod np_bdd;
pub mod runner;
pub mod verify;
