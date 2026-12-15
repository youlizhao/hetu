// Corresponds to: biodivine-lib-bdd/src/_impl_bdd/mod.rs (Task)
package cz.muni.fi.biodivine.libbdd;

/** Pair of pointers processed by binary apply. */
final class Task {
    final BddPointer left;
    final BddPointer right;

    Task(BddPointer left, BddPointer right) {
        this.left = left;
        this.right = right;
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof Task)) return false;
        Task t = (Task) o;
        return left.equals(t.left) && right.equals(t.right);
    }

    @Override
    public int hashCode() {
        int h = left.hashCode();
        h ^= right.hashCode() + 0x9e3779b9 + (h << 6) + (h >>> 2);
        return h;
    }
}
