// Corresponds to: biodivine-lib-bdd/src/_impl_bdd_variable.rs
package cz.muni.fi.biodivine.libbdd;

/**
 * A symbolic BDD variable (order index).
 */
public final class BddVariable implements Comparable<BddVariable> {
    public final int id; // uint16 in Rust

    public BddVariable(int id) {
        if (id < 0 || id > 0xffff) {
            throw new IllegalArgumentException("BddVariable id out of range: " + id);
        }
        this.id = id;
    }

    public int toIndex() {
        return id;
    }

    public static BddVariable fromIndex(int index) {
        return new BddVariable(index);
    }

    @Override
    public int compareTo(BddVariable o) {
        return Integer.compare(this.id, o.id);
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof BddVariable)) return false;
        return id == ((BddVariable) o).id;
    }

    @Override
    public int hashCode() {
        return id;
    }

    @Override
    public String toString() {
        return "v" + id;
    }
}
