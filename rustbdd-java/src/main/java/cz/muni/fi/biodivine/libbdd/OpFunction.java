// Corresponds to: biodivine-lib-bdd/src/op_function.rs
package cz.muni.fi.biodivine.libbdd;

/**
 * Terminal short-circuit functions for binary BDD apply.
 * Primitive codes: {@code -1} = non-terminal / unknown, {@code 0} = false, {@code 1} = true.
 */
public final class OpFunction {
    public static final int UNK = -1;

    private OpFunction() {}

    @FunctionalInterface
    public interface Fn {
        Boolean apply(Boolean left, Boolean right);
    }

    /** Returns 0/1 if decided, {@link #UNK} to recurse. Inputs are 0/1 or UNK. */
    @FunctionalInterface
    public interface PrimFn {
        int apply(int left, int right);
    }

    public static int asTerm(int pointer) {
        return pointer < 2 ? pointer : UNK;
    }

    public static final PrimFn AND = new PrimFn() {
        public int apply(int l, int r) {
            if (l == 1 && r == 1) return 1;
            if (l == 0 || r == 0) return 0;
            return UNK;
        }
    };

    public static final PrimFn OR = new PrimFn() {
        public int apply(int l, int r) {
            if (l == 0 && r == 0) return 0;
            if (l == 1 || r == 1) return 1;
            return UNK;
        }
    };

    public static final PrimFn IMP = new PrimFn() {
        public int apply(int l, int r) {
            if (l == 1 && r == 0) return 0;
            if (l == 0 || r == 1) return 1;
            return UNK;
        }
    };

    public static final PrimFn IFF = new PrimFn() {
        public int apply(int l, int r) {
            if (l >= 0 && r >= 0) return l == r ? 1 : 0;
            return UNK;
        }
    };

    public static final PrimFn XOR = new PrimFn() {
        public int apply(int l, int r) {
            if (l >= 0 && r >= 0) return l ^ r;
            return UNK;
        }
    };

    public static final PrimFn AND_NOT = new PrimFn() {
        public int apply(int l, int r) {
            if (l == 0 || r == 1) return 0;
            if (l == 1 && r == 0) return 1;
            return UNK;
        }
    };
}
