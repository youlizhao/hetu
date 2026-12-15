// Corresponds to: biodivine-lib-bdd/src/_impl_bdd_pointer.rs
package cz.muni.fi.biodivine.libbdd;

/**
 * Pointer into a BDD node vector (0=false, 1=true, >=2 decision nodes).
 */
public final class BddPointer implements Comparable<BddPointer> {
    public int raw; // uint32 in Rust

    public BddPointer(int raw) {
        this.raw = raw;
    }

    public static BddPointer zero() {
        return new BddPointer(0);
    }

    public static BddPointer one() {
        return new BddPointer(1);
    }

    public boolean isZero() {
        return raw == 0;
    }

    public boolean isOne() {
        return raw == 1;
    }

    public boolean isTerminal() {
        return raw < 2;
    }

    public int toIndex() {
        return raw;
    }

    public static BddPointer fromIndex(int index) {
        return new BddPointer(index);
    }

    public static BddPointer fromBool(boolean value) {
        return value ? one() : zero();
    }

    /** null if non-terminal. */
    public Boolean asBool() {
        if (raw == 0) return Boolean.FALSE;
        if (raw == 1) return Boolean.TRUE;
        return null;
    }

    public void flipIfTerminal() {
        if (raw < 2) {
            raw = (raw + 1) % 2;
        }
    }

    @Override
    public int compareTo(BddPointer o) {
        return Integer.compare(this.raw, o.raw);
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof BddPointer)) return false;
        return raw == ((BddPointer) o).raw;
    }

    @Override
    public int hashCode() {
        return raw;
    }

    @Override
    public String toString() {
        if (raw == 0) return "0";
        if (raw == 1) return "1";
        return "@" + raw;
    }
}
