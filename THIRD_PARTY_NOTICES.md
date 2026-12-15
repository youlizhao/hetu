# Third-party notices

## Source code

- [biodivine-lib-bdd 0.5.27](https://github.com/sybila/biodivine-lib-bdd) is licensed under MIT. Copyright (c) 2019-2021 Sybila Systems Biology Laboratory. HeTu supplies a patch and a Java port under `cz.muni.fi.biodivine.libbdd`. Preserve the [upstream MIT notice](rustbdd-java/src/main/resources/META-INF/licenses/biodivine-lib-bdd-MIT.txt) with these adaptations. The setup script downloads the Rust source into `vendor/`; it is not checked in.
- The Java package `cz.muni.fi.biodivine.libbdd` implements the subset of the Rust library needed for FIB encoding. It is part of this repository, not an official Java release by the upstream authors. The upstream attribution applies to the Rust code on which the port is based.

## Java distribution

The Maven assembly includes [Gson 2.10.1](https://github.com/google/gson/tree/gson-parent-2.10.1), licensed under [Apache-2.0](rustbdd-java/src/main/resources/META-INF/licenses/Gson-Apache-2.0.txt). The Java resources include the Gson and biodivine license texts under `META-INF/licenses/`. Verify both entries in the final JAR before distribution. JUnit is a test-only dependency.

## Rust distribution

`Cargo.lock` identifies the resolved Rust dependencies. Before distributing compiled binaries, collect and include the applicable copyright and license notices for dependencies in each release artifact. In particular, `unicode-ident` 1.0.26 declares `(MIT OR Apache-2.0) AND Unicode-3.0`; retain its [Unicode notice](https://docs.rs/crate/unicode-ident/1.0.26/source/LICENSE-UNICODE) in addition to the selected code license where applicable. This document is not a complete binary distribution notice bundle.

TOBDD is referenced for comparison and is not distributed in this repository.
