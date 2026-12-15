// Corresponds to: biodivine-lib-bdd/src/_impl_bdd_node.rs
package cz.muni.fi.biodivine.libbdd;

/**
 * One node in a BDD: (var, low, high). Terminals store num_vars in {@code var}.
 */
public final class BddNode {
    public BddVariable var;
    public BddPointer lowLink;
    public BddPointer highLink;

    public BddNode(BddVariable var, BddPointer lowLink, BddPointer highLink) {
        this.var = var;
        this.lowLink = lowLink;
        this.highLink = highLink;
    }

    public static BddNode mkZero(int numVars) {
        return new BddNode(new BddVariable(numVars), BddPointer.zero(), BddPointer.zero());
    }

    public static BddNode mkOne(int numVars) {
        return new BddNode(new BddVariable(numVars), BddPointer.one(), BddPointer.one());
    }

    public static BddNode mkNode(BddVariable var, BddPointer lowLink, BddPointer highLink) {
        return new BddNode(var, lowLink, highLink);
    }

    public boolean isTerminal() {
        return lowLink.equals(highLink) && (lowLink.isOne() || lowLink.isZero());
    }

    public boolean isOne() {
        return isTerminal() && lowLink.isOne();
    }

    public boolean isZero() {
        return isTerminal() && lowLink.isZero();
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof BddNode)) return false;
        BddNode n = (BddNode) o;
        return var.equals(n.var) && lowLink.equals(n.lowLink) && highLink.equals(n.highLink);
    }

    @Override
    public int hashCode() {
        int h = var.hashCode();
        h ^= lowLink.hashCode() + 0x9e3779b9 + (h << 6) + (h >>> 2);
        h ^= highLink.hashCode() + 0x9e3779b9 + (h << 6) + (h >>> 2);
        return h;
    }
}
