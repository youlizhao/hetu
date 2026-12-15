# HeTu source guide

Start with [`src/runner.rs`](src/runner.rs) to follow a run from dataset loading through
FIB encoding and verification. The three [entry points](src/bin/) select different
combinations of encoders and reachability verifiers from the same Rust library:

```text
hetu (bin/hetu.rs)            = encode::npbdd + verify::npnet
hetu-wo-npbdd (bin/hetu_wo_npbdd.rs) = encode::plain + verify::npnet
hetu-wo-npnet (bin/hetu_wo_npnet.rs) = encode::npbdd + verify::toponet
```

Reachability and failure detection can run independently. Path tracing requires detection
but only needs reachability when tracing successful deliveries. See the [top-level README](../README.md#using-hetu)
for command-line options and output files.

## Code layout

```text
src/
├── lib.rs                  module list
├── config.rs               command-line options and environment settings
├── runner.rs               the run loop shared by the three programs: load, encode, then the selected stages
├── bin/                    hetu.rs, hetu_wo_npbdd.rs, hetu_wo_npnet.rs: entry points, a few lines each
├── model/                  network model and dataset loading
├── np_bdd/                 NP-BDD: predicate table, cache layers, adaptive gates
├── encode/                 encoders
├── verify/                 verifiers
├── detect/                 stage 2: blackhole and loop detection
├── locate/                 stage 3: path tracing and rule localization
└── biodivine-lib-bdd-0.5.27.patch   our changes to the BDD library
```

### `model/`: network model and dataset loading

| File | Contents |
| --- | --- |
| `dataset.rs` | Reads a dataset directory: `topology.json`, `edge_devices`, `packet_space.json` and `routes/` (one FIB file per device). |
| `topology.rs` | The physical topology: each device's ports and their peers. |
| `device.rs` | A device: its FIB rules until they are encoded, its prefixes from `packet_space.json`, the predicate of each port after encoding, and its local delivery (`T_v`) and explicit discard (`Z_v`) spaces. |
| `rule.rs`, `forward_action.rs`, `port.rs` | A FIB rule (prefix and action), the action (type and output ports), and a port with its peer. |
| `space.rs` | BDD encoding of packet spaces: one variable per header bit, shared by every BDD in a run. |
| `lec.rs` | Local equivalence class: the packets a device forwards with one action. |
| `encode_state.rs` | Each rule's effective hit space, recorded only when stage 3 runs. |
| `metrics.rs` | The result CSV and allocator purging. |

### `np_bdd/`: NP-BDD

| File | Contents |
| --- | --- |
| `table.rs` | The global predicate table. Every BDD gets a u32 id and equal BDDs get the same id. The table is bounded; evicted entries are dropped and recomputed on demand. |
| `layer_cache.rs` | The three cache layers, keyed by table ids: L1 caches a whole rule, L2 one rule step (prefix encoding, hit computation, port merge), L3 single BDD operations (AND, OR, NOT). |
| `gate.rs` | Adaptive cache shutdown: each cache switches itself off when its hit rate stays below the break-even rate, and keeps sampling so it can switch back on. |
| `cache/` | Concurrent containers: `clock.rs` (bounded CLOCK cache), `weighted_clock.rs` (CLOCK bounded by bytes, used by the table), `pinned_slots.rs` (lock-free id-indexed slots for hot entries). |

### `encode/`: encoders

`mod.rs` is the driver shared by the three encoders: it reads each device's rule file, sorts the
rules longest prefix first, encodes them, and frees the rules. For each rule,
hit = prefix ∧ ¬used, used ∨= hit, and port ∨= hit for each output port.

| File | Encoder | Used by |
| --- | --- | --- |
| `npbdd.rs` | NP-BDD: every step works on table ids and goes through the cache layers. | `hetu`, `hetu-wo-npnet` |
| `plain.rs` | Plain RustBDD: direct BDD operations without network-level memoization. | `hetu-wo-npbdd` |
| `full_space.rs` | O(R log R) full-IPv4-space LPM encoder preserving `NULL` discards (`Z_v`) and `self->self` local deliveries (`T_v`) for Stage 2 Algorithm S5. | all three programs when full-space encoding is on (`HETU_FULL_SPACE`, default with `--detect 1`) |

### `verify/`: verifiers

All-pair reachability between edge devices, propagating packet space backward from
destinations.

| File | Contents | Used by |
| --- | --- | --- |
| `npnet.rs` | NP-Net: verifies a whole neighborhood of destinations with one backward traversal; the rest of the network is built lazily and connected through entrance tunnels. | `hetu`, `hetu-wo-npbdd` |
| `neighborhood.rs` | Groups destination devices into neighborhoods. | NP-Net |
| `toponet.rs`, `topo_node.rs` | Per-Net: propagate each destination's packet space backward until no device's verified space grows. This is the HeTu ablation, not the [standalone TopoNet baseline](../toponet-rust/). | `hetu-wo-npnet` |
| `announcement.rs`, `cib_tuple.rs`, `context.rs` | Types of Per-Net: an announced packet space with its count, an entry of a node's counting information base, and an announcement in flight. | `hetu-wo-npnet` |

### `detect/`: stage 2, blackhole and loop detection

| File | Contents |
| --- | --- |
| `graph.rs` | `DetectGraph`: devices as nodes, one edge per port that forwards something to a device, labelled with the port predicate. `reverse_index()` gives the in-edges for backward walks. |
| `backward.rs` | Algorithm S5 (Algorithms S6–S8): single-pass backward detection over the full IPv4 header space (`⊤`). Computes local blackhole seeds `B^0_v = A_v ∧ ((⊤ \ (C_v ∨ T_v)) ∨ Z_v)` (Algorithm S6) and cyclic-SCC loop greatest fixed points `K*_v` (Algorithm S7), then propagates both backward via delta worklists (Algorithm S8) into `B_v` and `L_v` for every source simultaneously. |

### `locate/`: stage 3, path tracing and rule localization

| File | Contents |
| --- | --- |
| `mod.rs` | Samples one concrete packet from the space to explain (delivered: `R_s`; blackhole / loop: stage 2's `B_s` / `L_s`), recovers a path by BFS from the source over edges that forward the packet and only through devices whose space still contains it, locates the rule on each hop, and replays the path with an independent checker. |
| `rule_locate.rs` | Rule localization: the rules of a device whose effective hit space contains the packet. Rules are grouped by prefix length, and a group whose union misses the packet is skipped. |
