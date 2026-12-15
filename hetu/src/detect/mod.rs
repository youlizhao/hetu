//! Stage 2: full-header-space blackhole and loop detection on the encoded network
//! (Algorithm S5, backed by Algorithms S6–S8).
//!
//! [`backward`] operates on [`graph::DetectGraph`] (devices as nodes, port predicates as
//! edge labels, `self->self` local delivery `T_v` folded into `covered`, and explicit
//! `NULL` discards in `z`). One full-space pass over `⊤` computes, for every source
//! simultaneously, all IPv4 headers that can reach a blackhole (`B_s`) or a
//! packet-compatible forwarding loop (`L_s`).

pub mod backward;
pub mod graph;
