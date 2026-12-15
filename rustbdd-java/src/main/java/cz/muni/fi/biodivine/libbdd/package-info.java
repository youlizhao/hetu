/**
 * Java port of <a href="https://github.com/sybila/biodivine-lib-bdd">biodivine-lib-bdd</a>
 * (MIT licensed), the owned-graph ROBDD library written in Rust.
 *
 * <p>Class names follow the upstream Rust types: {@code Bdd}, {@code BddNode},
 * {@code BddPointer}, {@code BddVariable}, {@code BddVariableSet},
 * {@code BddVariableSetBuilder}, {@code BddPartialValuation}, {@code OpFunction},
 * {@code Task} and {@code BooleanOps} (the {@code apply}-based and / or / not). Only the
 * subset needed for data-plane encoding is ported: {@code mkTrue}, {@code mkFalse},
 * {@code mkVar}, {@code mkConjunctiveClause}, {@code and}, {@code or} and {@code not}.
 */
package cz.muni.fi.biodivine.libbdd;
