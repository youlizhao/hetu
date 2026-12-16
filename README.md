# HeTu

HeTu runs on a single server and verifies the forwarding behavior of the underlay
in hyper-scale data center networks (DCNs). It checks reachability between all
ordered pairs of edge devices in two parallelized stages:

- **Encoding (NP-BDD).** For each output port, NP-BDD uses a binary decision diagram
  (BDD) to represent the set of packets that a device's forwarding information base
  (FIB) directs to that port. A global predicate table and adaptive caches let NP-BDD
  reuse rule computations and BDD operations across devices.
- **Verification (NP-Net).** NP-Net groups destination devices into neighborhoods
  and propagates packet sets backward through the network. It checks all destinations
  in each neighborhood in a single traversal rather than traversing the network once
  per destination.

HeTu also detects blackholes and forwarding loops over the destination header
space (the union of all edge devices' prefixes). For each detected failure, it
can trace a concrete packet's path and identify which FIB rules matched at each
hop.

This repository accompanies our manuscript *HeTu: Efficient Data-Plane Verification
for Hyper-Scale Underlay DCNs on a Single Server*, which we have submitted for
journal publication.

An earlier version of this work titled *HeTu: High-Performance Centralized Parallel Data-Plane Verification for Hyper-Scale DCN* appeared at the 2025 IEEE 33rd International
Conference on Network Protocols (ICNP). Read the conference paper in the
[IEEE Computer Society Digital Library](https://www.computer.org/csdl/proceedings-article/icnp/2025/11192409/2aMnCR93XC8)
or on [IEEE Xplore](https://ieeexplore.ieee.org/document/11192409).

## Repository structure

| Directory | Contents |
| --- | --- |
| [`datasets/`](datasets/) | FatTree4 (20 devices), [dataset availability and generation](datasets/README.md), and the [input format](datasets/input_format.md). |
| [`hetu/`](hetu/) | HeTu in Rust: the encoders, the verifiers, failure detection, path tracing and the three HeTu programs. See the [HeTu source guide](hetu/README.md). |
| [`toponet-rust/`](toponet-rust/) | TopoNet re-implemented in Rust, the verification baseline in the shared Cargo workspace. |
| [`scripts/`](scripts/) | BDD setup, the FatTree4 reachability check, and three [batch experiment scripts](#running-batch-experiments). |
| [`rustbdd-java/`](rustbdd-java/) | RustBDD_Java: the encoder running on a Java port of biodivine-lib-bdd, used to compare BDD libraries (Maven project). |
| [`tobdd-cpp/`](tobdd-cpp/) | The same plain encoder on the C++ library [TOBDD](#tobdd) (CMake project). |
| [`pdfs-pbfs/`](pdfs-pbfs/) | PDFS and PBFS: path-enumeration baselines for blackhole and loop detection. |

## HeTu versions

The three HeTu programs share one code base and differ only in which encoder and which
verifier they combine, so each ablation isolates the effect of one technique.

| Program | Encoding | Verification | Purpose |
| --- | --- | --- | --- |
| `hetu` | NP-BDD | NP-Net | HeTu |
| `hetu-wo-npbdd` | plain RustBDD, no network-level memoization | NP-Net | HeTu without NP-BDD (ablation) |
| `hetu-wo-npnet` | NP-BDD | Per-Net, one destination at a time | HeTu without NP-Net (ablation) |
| `toponet-rust` | plain RustBDD, no network-level memoization | Per-Net, one destination at a time | baseline |

`hetu-wo-npnet` keeps NP-BDD but replaces NP-Net with the per-destination verifier in
[`hetu/src/verify/toponet.rs`](hetu/src/verify/toponet.rs). It does not invoke the
standalone `toponet-rust` baseline, which uses plain RustBDD and runs one counting-based
backward traversal per destination, processing destinations in parallel.

## BDD libraries for encoding

All Rust programs use the same patched version of `biodivine-lib-bdd` 0.5.27.
**NP-BDD** uses network-level memoization to reuse the results of rule computations and
BDD operations across devices. **Plain RustBDD** encodes each device's rules independently.

The [library patch](hetu/src/biodivine-lib-bdd-0.5.27.patch) optimizes individual BDD
operations for both encoders. It adds a fast path for common OR cases (`or_fast_path`)
and a dense table that caches intermediate results within a single `apply` call
(`dense_memo`). Only NP-BDD reuses results across calls and devices.

RustBDD_Java is a Java implementation based on the Rust library
[biodivine-lib-bdd](https://github.com/sybila/biodivine-lib-bdd). It implements the
subset of BDD operations required for FIB encoding and is provided for experimental
comparison. It is not an official Java release of the upstream project.

| Encoder / library | Language | Network-level memoization | Where | Used by |
| --- | --- | --- | --- | --- |
| **NP-BDD** | Rust | Yes | [`hetu/src/np_bdd/`](hetu/src/np_bdd/), [`encode/npbdd.rs`](hetu/src/encode/npbdd.rs) | `hetu`, `hetu-wo-npnet` |
| Plain RustBDD (patched biodivine-lib-bdd) | Rust | No | [`encode/plain.rs`](hetu/src/encode/plain.rs), [`toponet-rust/`](toponet-rust/) | `hetu-wo-npbdd`, `toponet-rust` |
| RustBDD_Java (Java port of biodivine-lib-bdd) | Java | No | [`rustbdd-java/`](rustbdd-java/) | `rustbdd-java` |
| TOBDD (plain encoding) | C++ | No | [`tobdd-cpp/`](tobdd-cpp/); see [TOBDD](#tobdd) | `tobdd-encoder` |

## Requirements

### Hardware

| Resource | FatTree4 example | Large-scale batch experiments (recommended) |
| --- | --- | --- |
| Memory | Minimum 8 GB RAM | 256 GB RAM or more |
| CPU | Multi-core processor | At least 40 physical cores (80 hardware threads) |
| Storage | At least 1 GB of free disk space | Enough space for all datasets, build artifacts, and results, with room for additional datasets |

For networks larger than FatTree4, we recommend at least 16 GB of RAM. For large-scale
batch experiments, use a server with the specifications above. Machines with fewer
cores or less memory can still run workloads that fit in memory, but runs may take
longer. Large datasets can dominate disk usage, so check their sizes before downloading
or generating them.

### Software

- **Rust programs:** Linux, Rust 1.85 or newer, a C toolchain, `curl`, and `patch`.
- **Scripts:** Bash 4 or newer.
- **Java encoder only:** Java 17 and Maven.
- **TOBDD encoder only:** Git, `curl`, CMake, and a C++17 compiler.
- **Optional:** GNU time for peak memory measurements.

## How to build

Run all commands from the repository root. Java is not required for the Rust programs.

```bash
scripts/setup_bdd.sh  # fetch and patch biodivine-lib-bdd 0.5.27 into vendor/ once
cargo build --release
target/release/hetu --help
```

The workspace build produces `hetu`, `hetu-wo-npbdd`, `hetu-wo-npnet`, `toponet-rust`,
`pdfs`, and `pbfs` under `target/release/`. To build individual baselines instead,
run `scripts/setup_bdd.sh` once, then select a package:

```bash
cargo build --release -p toponet-rust  # target/release/toponet-rust
cargo build --release -p pdfs-pbfs     # target/release/{pdfs,pbfs}
```

Run the PDFS and PBFS failure-detection baselines on FatTree4:

```bash
target/release/pdfs --data-dir datasets --dataset fattree4 --output results/pdfs
target/release/pbfs --data-dir datasets --dataset fattree4 --output results/pbfs
```

**Optional Java encoder** (Java 17 and Maven):

```bash
mvn -q -f rustbdd-java/pom.xml package  # rustbdd-java/target/rustbdd-java.jar
```

**Optional C++ encoder (TOBDD):** The setup script downloads TOBDD and the
nlohmann/json header into `vendor/`, then builds the encoder with CMake. Run it on
FatTree4 with:

```bash
scripts/setup_tobdd.sh
tobdd-cpp/build/tobdd-encoder --data-dir datasets --dataset fattree4 --output results
```

## Using HeTu

### Functionality and command-line options

`hetu` encodes the forwarding rules, then runs the selected stages. By default it checks
only all-pair reachability. The two HeTu ablations accept the same options.

| Stage | Switch | Environment | Default | Output |
| --- | --- | --- | --- | --- |
| All-pair reachability | `--reach 0/1` | `HETU_REACH` | `1` | `<program>.csv` |
| Blackhole and loop detection | `--detect 0/1` | `HETU_DETECT` | `0` | `detect.csv`, `detect_summary.csv` |
| Path tracing and FIB rule localization | `--locate 0/1` | `HETU_LOCATE` | `0` | `locate.txt`, `locate_times.csv` |

Use `0` to disable a stage and `1` to enable it. Reachability and detection can run
independently or together. Tracing requires detection. Enable reachability as well to
trace selected reachable pairs. At least one stage switch must be enabled.

| Option | Environment | Default | Meaning |
| --- | --- | --- | --- |
| `--data-dir <DIR>` | `DATA_DIR` | required | Dataset directory or parent of named datasets. |
| `--dataset <NAME[,NAME...]>` | – | – | Run one or more named datasets. Takes precedence over `--k-list`. |
| `--k-list <K[,K...]>` | `K_LIST` | – | Run `fattree<k>` for each size, e.g. `--k-list 4,8`. |
| `--threads <N>` | `RAYON_NUM_THREADS` | all available cores | Set the worker thread count. |
| `--output <DIR>` | `OUTPUT_DIR` | `results` | Write result files here. |
| `--encode-only` | – | off | Stop after encoding. Cannot be combined with `--locate 1`. With `--reach 1` (the default) it still writes a `0, 0, 0` row to `<program>.csv`. |
| `--progress` | – | off | Print encoding progress every 30 seconds. |
| `--help` | – | – | Print usage and exit. |

The standalone `toponet-rust` program accepts `--data-dir`, `--dataset`, `--threads`,
and `--output`. It reads `K_LIST` when `--dataset` is omitted but has no `--k-list` flag.
Its `toponet-rust.csv` reports `dataset`, `reachable`, `unreachable`, and `total`, not timings.

For a [custom dataset](datasets/input_format.md), point `--data-dir` directly at its
directory, or specify a parent and `--dataset NAME`. HeTu looks for `fattree/NAME`
under that parent first, then `NAME`. The detection and tracing files do not include the
dataset name: a run with several datasets writes them to `<output>/<dataset>/`, but separate
runs need separate output directories.

**Additional detection and tracing settings** are environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `HETU_FULL_SPACE` | `1` with detection, otherwise `0` | Encode the full IPv4 FIB without endpoint-prefix pruning. |
| `HETU_DELIVERY_FROM_PS` | `auto` | Use `self->self` rules for local delivery; if no device has any (as in the synthetic networks), use the edge packet spaces instead. `0` uses only self rules; `1` always adds the edge packet spaces to local delivery and removes them from the edges' outgoing traffic. |
| `HETU_STOP_AT_EDGE` | `0` | Set to `1` to stop backward propagation at edge sources. Use it only if they never carry transit traffic. |
| `HETU_TRACE_SRC` | all edge devices | Limit detection output and tracing to one source. |
| `HETU_TRACE_DST` | first destination | Select a reachable destination to trace; `*` selects all destinations. |
| `HETU_TRACE_PAIRS` | – | Select reachable pairs as `src:dst,...` or `@FILE` instead of using the source/destination defaults. It also limits the detection output to the listed sources. |
| `HETU_LOCATE_THREADS` | `--threads` | Set the number of tracing and rule-localization workers. |


## Running the FatTree4 example

The bundled `datasets/fattree4` network (k=4 FatTree with ECMP) contains 20 devices, 32 links (64 ports), and 264 rules (160 prefix entries).

### All-pair reachability

```bash
target/release/hetu          --data-dir datasets --dataset fattree4 --output results
target/release/hetu-wo-npbdd --data-dir datasets --dataset fattree4 --output results
target/release/hetu-wo-npnet --data-dir datasets --dataset fattree4 --output results
target/release/toponet-rust  --data-dir datasets --dataset fattree4 --output results
```

All 56 ordered pairs of distinct edge devices (8 × 7) should be reachable. Each program
writes its counts to `results/<program>.csv`. To build and run all four programs and
check that their reported counts agree, use:

```bash
scripts/run_example_allpair.sh
```

```text
hetu           Reachable: 56, Unreachable: 0, Total: 56
hetu-wo-npbdd  Reachable: 56, Unreachable: 0, Total: 56
hetu-wo-npnet  Reachable: 56, Unreachable: 0, Total: 56
toponet-rust   Reachable: 56, Unreachable: 0, Total: 56
OK: all programs agree.
```

The script compares aggregate counts, not individual pairs. It clears its output
directory (`results/example/`, or `$OUTPUT_DIR/example/` when it is set) before each run.

### Blackhole and loop detection

Run detection and FIB rule localization together, without repeating the all-pair check:

```bash
target/release/hetu --data-dir datasets --dataset fattree4 \
    --reach 0 --detect 1 --locate 1 --output results
```

`--detect 1` checks the destination header space (`H_EP`, the union of all edge devices'
prefixes) using Algorithm S5, including explicit
`NULL` discards and local deliveries. `--locate 1` selects a concrete witness packet for
each detected failure, traces its path, and identifies the matching FIB rules. Omit
`--locate 1` for detection alone. With `--reach 1`, HeTu also traces reachable pairs (by
default every source to the first destination by name); set, for example,
`HETU_TRACE_PAIRS=Node0:Node1` to choose them.

| File in `results/` | Contents |
| --- | --- |
| `detect.csv` | Per-source blackhole and loop flags, affected IPv4 address counts, counts within the endpoint space, and local explicit drops. |
| `detect_summary.csv` | Detection timings, seed counts, and strongly connected component statistics. |
| `locate.txt` | Witness packet, path, matched rules, termination reason, and independent replay result for each trace. |
| `locate_times.csv` | Path recovery and rule localization times per trace in milliseconds. |

Example row from `detect.csv`:

```csv
src,has_blackhole,has_loop,bh_ipv4,loop_ipv4,bh_in_ep_ipv4,loop_in_ep_ipv4,bh_null_ipv4
Node0,0,0,0,0,0,0,0
```

FatTree4 has no default route and no `self->self` rules, so local delivery uses the
packet spaces of the eight edge devices. Over the destination header space (`H_EP`), all
eight sources report no blackholes and no forwarding loops, consistent with all 56 pairs
being reachable in the [all-pair check](#all-pair-reachability).

The path-enumeration baselines PDFS and PBFS search every forwarding path from each source
with DFS or BFS (sources in parallel, two-hour budget by default) and report the same
per-source results, with a `complete` column after `src`:

```bash
target/release/pdfs --data-dir datasets --dataset fattree4 --output results
target/release/pbfs --data-dir datasets --dataset fattree4 --output results
```

## Comparing FIB encoding across BDD libraries

### NP-BDD, Plain RustBDD, and RustBDD_Java

Run the encoders on the same FIBs without reachability verification. [Build the Rust
programs and the optional Java encoder](#how-to-build) before running these commands.

```bash
# NP-BDD: network-level memoization
target/release/hetu --encode-only --data-dir datasets --dataset fattree4 --output results

# Plain RustBDD: same Rust library without NP-BDD
target/release/hetu-wo-npbdd --encode-only --data-dir datasets --dataset fattree4 --output results

# RustBDD_Java: plain encoding with the Java port
java -jar rustbdd-java/target/rustbdd-java.jar --data-dir datasets --dataset fattree4 --output results
```

Compare the two Rust runs to isolate network-level memoization. Comparing the plain
Rust and Java encoders also reflects differences in language and runtime. The Java
encoder reports `Devices: 20, Rules: 264, Ports: 64`: the devices and rules of the input,
and the ports that receive a non-empty predicate. These counts do not establish
equivalence of the encoded predicates. `Encoder.java` encodes each device's rules in file
order.

### TOBDD

[TOBDD](https://github.com/guodong/tobdd) is an external C++ library (Apache-2.0) and is
not distributed with this repository. [`tobdd-cpp/`](tobdd-cpp/) runs the same plain
encoding as [`Encoder.java`](rustbdd-java/src/main/java/hetu/rustbddjava/Encoder.java) on
TOBDD, with each device's FIB sorted in descending prefix length: starting with empty
`used` and per-port predicates, each rule computes `hit = prefix ∧ ¬used`, updates
`used ∨= hit`, and merges `hit` into each output port with `port ∨= hit`.

`scripts/setup_tobdd.sh` clones TOBDD at a fixed commit and downloads the nlohmann/json
header into `vendor/` (network access is needed once), then builds the encoder with CMake.
Only TOBDD's lock-free sources are compiled, so TBB is not needed. To run it on FatTree4:

```bash
scripts/setup_tobdd.sh
tobdd-cpp/build/tobdd-encoder --data-dir datasets --dataset fattree4 --output results
```

```text
Dataset: fattree4
Devices: 20, Rules: 264, Ports: 64
Encoding: 0.002 s (threads=20)
```

It accepts `--data-dir`, `--dataset`, `--threads`, and `--output`, and appends
`dataset, devices, rules, ports` to `results/tobdd.csv`. `Encoding` is the time to read,
sort, and encode the route files. `TOBDD_TABLE_SIZE` and `TOBDD_CACHE_SIZE` set the node
table and cache sizes (defaults 2^26 and 2^24 entries).

## Running batch experiments

Each script builds the selected implementations and starts a separate process for each
program and dataset. With no arguments, the scripts use the bundled FatTree4 dataset.
For larger runs, supply your own [datasets](datasets/input_format.md).

| Environment variable | Default | Meaning |
| --- | --- | --- |
| `DATA_DIR` | `datasets` | Parent directory of the named datasets. |
| `K_LIST` | `4` | Comma-separated FatTree sizes, e.g. `40,80`. |
| `DATASETS` | unset | Comma-separated names, e.g. `fattree4,DCN`. Overrides `K_LIST`. |
| `THREADS` | all available cores | Worker threads per process. |
| `PROGRAMS` | varies by script | Space-separated subset of that script's programs. |
| `OUTPUT_DIR` | `results` | Parent of `<benchmark>/<dataset>/` result directories. |
| `FATTREE_GATE` | `1` for `fattree<k>`, otherwise `0` | Set to `0` to use adaptive gates or `1` to force the FatTree settings. |

For NP-BDD on FatTree, the batch scripts set
`HETU_GATE_FORCE=L1_COMPLETE_RULE=off,L2_MERGE_PORT_SPACE=off,L3_AND=off,L3_NOT=off`
to skip warm-up for caches with low hit rates. Use `FATTREE_GATE=0` to match the
default gate configuration of the individual example commands.

### Run reachability checks across datasets

```bash
DATA_DIR=/data K_LIST=40,80 THREADS=80 scripts/run_all_allpair.sh
```

Runs `hetu`, `hetu-wo-npbdd`, `hetu-wo-npnet`, and `toponet-rust`. Results go to
`results/allpair/<dataset>/`. Unlike the example script, this does not compare counts.

### Detect blackholes and loops across datasets

```bash
DATA_DIR=/data DATASETS=DCN THREADS=80 scripts/run_all_failure.sh
```
Runs HeTu detection only (`--reach 0 --detect 1 --locate 0`), so that reachability and
tracing are excluded, then `pdfs` and `pbfs` with the budget `TIME_LIMIT` (default `7200`
seconds). Results go to `results/failure/<dataset>/`.

### Compare FIB encoders across datasets

```bash
DATA_DIR=/data K_LIST=40,80 THREADS=80 scripts/run_all_bddlib.sh
```

Runs `hetu` and `hetu-wo-npbdd` in encode-only mode, `rustbdd-java` with Java 17
and Maven, and `tobdd` (built by `scripts/setup_tobdd.sh`). Set `JAVA_OPTS` to adjust the
JVM options (default `-Xmx64g`), or use `PROGRAMS="hetu hetu-wo-npbdd"` to run only the
Rust encoders. Results go to `results/bddlib/<dataset>/`.

# Measuring time and memory

The HeTu programs print wall time, CPU time, and the RSS-peak increase of stages 1 to 3,
but not the encoding time or the peak memory of the whole process. Measure each program
separately, excluding compilation. For reachability,
report encoding plus verification time. For encoding-only comparisons, report encoding
time alone. Include per-device FIB reads and sorting in encoding. For detection, see the
phase timings in `detect_summary.csv`.

| Program | Encoding | Verification |
| --- | --- | --- |
| HeTu and its two ablations | `encode_dataset(...)` in `hetu/src/encode/mod.rs` | `verify_reachability(...)` in `hetu/src/verify/mod.rs` |
| `toponet-rust` | `topo_runner.build()` in `toponet-rust/src/main.rs` | `topo_runner.verify()` in the same file |
| `rustbdd-java` | `Encoder.encode(...)` in `rustbdd-java/src/main/java/hetu/rustbddjava/Main.java` | – |

Take timestamps before and after each call using `std::time::Instant` in Rust or
`System.nanoTime()` in Java. HeTu's `encode_dataset(...)` and TopoNet's `build()` also
include network setup, so separate that work if comparing only FIB encoding. To measure peak process memory on Linux,
read the maximum resident set size reported by GNU time:

```bash
/usr/bin/time -v target/release/hetu --data-dir datasets --dataset fattree4 2>&1 | grep 'Maximum resident'
```

Alternatively, read `VmHWM` from `/proc/self/status` at the end of a run. To measure
phases separately, write `5` to `/proc/self/clear_refs` between phases and read `VmHWM`
after each phase.

## License

Xiyu Jiang, Peng Peng, and Lizhao You at Xiamen University (XMU) developed all
original code in this repository and released it under the [MIT License](LICENSE).

Third-party components retain their own licenses. See [Third-party notices](THIRD_PARTY_NOTICES.md).
