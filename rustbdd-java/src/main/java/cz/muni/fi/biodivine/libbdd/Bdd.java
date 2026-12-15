// Corresponds to: biodivine-lib-bdd/src/lib.rs (Bdd) + _impl_bdd/_impl_util.rs + boolean ops
package cz.muni.fi.biodivine.libbdd;

import java.util.Arrays;
import java.util.List;

/**
 * Owned-graph ROBDD. Nodes stored as parallel int arrays for the apply hot path.
 */
public final class Bdd {
    int[] varIds = new int[0];
    int[] lowRaws = new int[0];
    int[] highRaws = new int[0];
    int n;

    public Bdd() {}

    public Bdd(List<BddNode> nodes) {
        ensureCap(nodes.size());
        for (int i = 0; i < nodes.size(); i++) {
            BddNode node = nodes.get(i);
            varIds[i] = node.var.id;
            lowRaws[i] = node.lowLink.raw;
            highRaws[i] = node.highLink.raw;
        }
        n = nodes.size();
    }

    void ensureCap(int cap) {
        if (varIds.length >= cap) return;
        int c = varIds.length == 0 ? 4 : varIds.length;
        while (c < cap) c <<= 1;
        varIds = Arrays.copyOf(varIds, c);
        lowRaws = Arrays.copyOf(lowRaws, c);
        highRaws = Arrays.copyOf(highRaws, c);
    }

    void compact() {
        if (varIds.length == n) return;
        varIds = Arrays.copyOf(varIds, n);
        lowRaws = Arrays.copyOf(lowRaws, n);
        highRaws = Arrays.copyOf(highRaws, n);
    }

    void pushRaw(int var, int low, int high) {
        ensureCap(n + 1);
        varIds[n] = var;
        lowRaws[n] = low;
        highRaws[n] = high;
        n++;
    }

    public int size() {
        return n;
    }

    public int numVars() {
        return n == 0 ? 0 : varIds[0];
    }

    public boolean isTrue() {
        return n == 2;
    }

    public boolean isFalse() {
        return n == 1;
    }

    public Boolean asBool() {
        if (isTrue()) return Boolean.TRUE;
        if (isFalse()) return Boolean.FALSE;
        return null;
    }

    public BddPointer rootPointer() {
        return BddPointer.fromIndex(n - 1);
    }

    public BddPointer lowLinkOf(BddPointer node) {
        return new BddPointer(lowRaws[node.toIndex()]);
    }

    public BddPointer highLinkOf(BddPointer node) {
        return new BddPointer(highRaws[node.toIndex()]);
    }

    public BddVariable varOf(BddPointer node) {
        return new BddVariable(varIds[node.toIndex()]);
    }

    public void pushNode(BddNode node) {
        pushRaw(node.var.id, node.lowLink.raw, node.highLink.raw);
    }

    public static Bdd mkFalse(int numVars) {
        Bdd b = new Bdd();
        b.ensureCap(1);
        b.pushRaw(numVars, 0, 0);
        return b;
    }

    public static Bdd mkTrue(int numVars) {
        Bdd b = new Bdd();
        b.ensureCap(2);
        b.pushRaw(numVars, 0, 0);
        b.pushRaw(numVars, 1, 1);
        return b;
    }

    public static Bdd mkVar(int numVars, BddVariable var) {
        Bdd bdd = mkTrue(numVars);
        bdd.pushRaw(var.id, 0, 1);
        return bdd;
    }

    public static Bdd mkNotVar(int numVars, BddVariable var) {
        Bdd bdd = mkTrue(numVars);
        bdd.pushRaw(var.id, 1, 0);
        return bdd;
    }

    public static Bdd mkLiteral(int numVars, BddVariable var, boolean value) {
        return value ? mkVar(numVars, var) : mkNotVar(numVars, var);
    }

    /** Corresponds to Bdd::not / not_ */
    public Bdd not() {
        if (isTrue()) return mkFalse(numVars());
        if (isFalse()) return mkTrue(numVars());
        Bdd result = new Bdd();
        result.ensureCap(n);
        result.n = n;
        result.varIds = Arrays.copyOf(varIds, n);
        result.lowRaws = Arrays.copyOf(lowRaws, n);
        result.highRaws = Arrays.copyOf(highRaws, n);
        for (int i = 2; i < n; i++) {
            if (result.lowRaws[i] < 2) result.lowRaws[i] ^= 1;
            if (result.highRaws[i] < 2) result.highRaws[i] ^= 1;
        }
        return result;
    }

    public Bdd and(Bdd right) {
        if (isFalse() || right.isFalse()) return mkFalse(numVars());
        if (isTrue()) return right;
        if (right.isTrue()) return this;
        return BooleanOps.applyAnd(this, right);
    }

    public Bdd or(Bdd right) {
        if (isTrue() || right.isTrue()) return mkTrue(numVars());
        if (isFalse()) return right;
        if (right.isFalse()) return this;
        return BooleanOps.applyOr(this, right);
    }

    public Bdd imp(Bdd right) {
        return BooleanOps.apply(this, right, OpFunction.IMP);
    }

    public Bdd iff(Bdd right) {
        return BooleanOps.apply(this, right, OpFunction.IFF);
    }

    public Bdd xor(Bdd right) {
        return BooleanOps.apply(this, right, OpFunction.XOR);
    }

    public Bdd andNot(Bdd right) {
        return BooleanOps.apply(this, right, OpFunction.AND_NOT);
    }

    public static Bdd binaryOp(Bdd left, Bdd right, OpFunction.PrimFn op) {
        return BooleanOps.apply(left, right, op);
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof Bdd)) return false;
        Bdd other = (Bdd) o;
        if (n != other.n) return false;
        for (int i = 0; i < n; i++) {
            if (varIds[i] != other.varIds[i]
                    || lowRaws[i] != other.lowRaws[i]
                    || highRaws[i] != other.highRaws[i]) {
                return false;
            }
        }
        return true;
    }

    @Override
    public int hashCode() {
        int h = n;
        for (int i = 0; i < n; i++) {
            h = 31 * h + varIds[i];
            h = 31 * h + lowRaws[i];
            h = 31 * h + highRaws[i];
        }
        return h;
    }

    @Override
    public String toString() {
        if (isTrue()) return "true";
        if (isFalse()) return "false";
        return "Bdd(size=" + size() + ",vars=" + numVars() + ")";
    }
}
