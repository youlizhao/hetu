// Corresponds to: biodivine-lib-bdd/src/_impl_bdd/_impl_boolean_ops.rs (hot path, primitive maps)
package cz.muni.fi.biodivine.libbdd;

/**
 * Binary apply. Pointers are raw ints (0=false, 1=true, &gt;=2 nodes).
 * {@code finished} is open-addressing {@code long -> int}; {@code existing} is (var,low,high) -> ptr.
 */
final class BooleanOps {
    private static final int ABSENT = Integer.MIN_VALUE;

    private static final ThreadLocal<Scratch> TL = ThreadLocal.withInitial(Scratch::new);

    private BooleanOps() {}

    static final class Scratch {
        final LongToInt finished = new LongToInt(64);
        final NodeToInt existing = new NodeToInt(64);
        int[] stack = new int[128];

        void prepare(int guess, int numVars) {
            int stackNeed = Math.max(64, guess) * 2;
            if (stack.length < stackNeed) stack = new int[stackNeed];
            finished.ensure(guess);
            finished.clear();
            existing.ensure(guess);
            existing.clear();
            existing.put(numVars, 0, 0, 0);
            existing.put(numVars, 1, 1, 1);
        }
    }

    static Bdd apply(Bdd left, Bdd right, OpFunction.PrimFn terminalLookup) {
        return applyInner(left, right, terminalLookup, -1);
    }

    static Bdd applyAnd(Bdd left, Bdd right) {
        return applyInner(left, right, null, 0);
    }

    static Bdd applyOr(Bdd left, Bdd right) {
        return applyInner(left, right, null, 1);
    }

    static Bdd applyInner(
            Bdd left,
            Bdd right,
            OpFunction.PrimFn terminalLookup,
            int opcode) {
        final int numVars = left.numVars();
        if (right.numVars() != numVars) {
            throw new IllegalArgumentException("Var count mismatch: BDDs are not compatible.");
        }

        final int[] lVar = left.varIds;
        final int[] lLow = left.lowRaws;
        final int[] lHigh = left.highRaws;
        final int[] rVar = right.varIds;
        final int[] rLow = right.lowRaws;
        final int[] rHigh = right.highRaws;

        int guess = Math.max(left.n, right.n) + 2;
        Scratch scratch = TL.get();
        scratch.prepare(guess, numVars);
        LongToInt finished = scratch.finished;
        NodeToInt existing = scratch.existing;
        int[] stack = scratch.stack;
        int sp = 0;
        stack[sp++] = left.n - 1;
        stack[sp++] = right.n - 1;

        Bdd result = Bdd.mkTrue(numVars);
        result.ensureCap(guess);
        boolean isNotEmpty = false;

        while (sp > 0) {
            int r = stack[sp - 1];
            int l = stack[sp - 2];
            long onKey = pack(l, r);
            int done = finished.get(onKey);
            if (done != ABSENT) {
                sp -= 2;
                continue;
            }

            int lV = lVar[l];
            int rV = rVar[r];
            int decisionVar = lV < rV ? lV : rV;

            int lLo, lHi, rLo, rHi;
            if (lV != decisionVar) {
                lLo = lHi = l;
            } else {
                lLo = lLow[l];
                lHi = lHigh[l];
            }
            if (rV != decisionVar) {
                rLo = rHi = r;
            } else {
                rLo = rLow[r];
                rHi = rHigh[r];
            }

            int newLow = resolve(terminalLookup, opcode, finished, lLo, rLo);
            int newHigh = resolve(terminalLookup, opcode, finished, lHi, rHi);

            if (newLow != ABSENT && newHigh != ABSENT) {
                if (newLow == 1 || newHigh == 1) isNotEmpty = true;
                if (newLow == newHigh) {
                    finished.put(onKey, newLow);
                } else {
                    int existingPtr = existing.get(decisionVar, newLow, newHigh);
                    if (existingPtr != ABSENT) {
                        finished.put(onKey, existingPtr);
                    } else {
                        result.pushRaw(decisionVar, newLow, newHigh);
                        int root = result.n - 1;
                        existing.put(decisionVar, newLow, newHigh, root);
                        finished.put(onKey, root);
                    }
                }
                sp -= 2;
            } else {
                if (sp + 4 > stack.length) {
                    int[] ns = new int[stack.length * 2];
                    System.arraycopy(stack, 0, ns, 0, sp);
                    stack = ns;
                    scratch.stack = stack;
                }
                if (newLow == ABSENT) {
                    stack[sp++] = lLo;
                    stack[sp++] = rLo;
                }
                if (newHigh == ABSENT) {
                    stack[sp++] = lHi;
                    stack[sp++] = rHi;
                }
            }
        }
        if (!isNotEmpty) return Bdd.mkFalse(numVars);
        result.compact();
        return result;
    }

    private static int resolve(OpFunction.PrimFn op, int opcode, LongToInt finished, int lp, int rp) {
        int t;
        if (opcode == 0) {
            if (lp == 0 || rp == 0) return 0;
            if (lp == 1 && rp == 1) return 1;
            t = -1;
        } else if (opcode == 1) {
            if (lp == 1 || rp == 1) return 1;
            if (lp == 0 && rp == 0) return 0;
            t = -1;
        } else {
            t = op.apply(OpFunction.asTerm(lp), OpFunction.asTerm(rp));
            if (t >= 0) return t;
        }
        return finished.get(pack(lp, rp));
    }

    private static long pack(int left, int right) {
        return ((long) left << 32) | (right & 0xffffffffL);
    }

    /** Open addressing: packed task key -> pointer. Empty slots use ABSENT values. */
    static final class LongToInt {
        long[] keys;
        int[] vals;
        byte[] state; // 0 empty, 1 filled
        int mask;
        int size;

        LongToInt(int expect) {
            int cap = 16;
            while (cap < expect * 2) cap <<= 1;
            keys = new long[cap];
            vals = new int[cap];
            state = new byte[cap];
            mask = cap - 1;
        }

        void ensure(int expect) {
            int need = 16;
            while (need < expect * 2) need <<= 1;
            if (keys.length >= need) return;
            keys = new long[need];
            vals = new int[need];
            state = new byte[need];
            mask = need - 1;
            size = 0;
        }

        void clear() {
            java.util.Arrays.fill(state, (byte) 0);
            size = 0;
        }

        int get(long key) {
            int i = mix(key) & mask;
            while (state[i] != 0) {
                if (keys[i] == key) return vals[i];
                i = (i + 1) & mask;
            }
            return ABSENT;
        }

        void put(long key, int val) {
            if (size * 2 >= keys.length) grow();
            int i = mix(key) & mask;
            while (state[i] != 0) {
                if (keys[i] == key) {
                    vals[i] = val;
                    return;
                }
                i = (i + 1) & mask;
            }
            state[i] = 1;
            keys[i] = key;
            vals[i] = val;
            size++;
        }

        private void grow() {
            long[] ok = keys;
            int[] ov = vals;
            byte[] os = state;
            int ncap = keys.length << 1;
            keys = new long[ncap];
            vals = new int[ncap];
            state = new byte[ncap];
            mask = ncap - 1;
            size = 0;
            for (int i = 0; i < ok.length; i++) {
                if (os[i] != 0) put(ok[i], ov[i]);
            }
        }

        private static int mix(long k) {
            k ^= (k >>> 33);
            k *= 0xff51afd7ed558ccdL;
            k ^= (k >>> 33);
            return (int) k;
        }
    }

    static final class NodeToInt {
        int[] vars;
        int[] lows;
        int[] highs;
        int[] vals;
        byte[] state;
        int mask;
        int size;

        NodeToInt(int expect) {
            int cap = 16;
            while (cap < expect * 2) cap <<= 1;
            vars = new int[cap];
            lows = new int[cap];
            highs = new int[cap];
            vals = new int[cap];
            state = new byte[cap];
            mask = cap - 1;
        }

        void ensure(int expect) {
            int need = 16;
            while (need < expect * 2) need <<= 1;
            if (vars.length >= need) return;
            vars = new int[need];
            lows = new int[need];
            highs = new int[need];
            vals = new int[need];
            state = new byte[need];
            mask = need - 1;
            size = 0;
        }

        void clear() {
            java.util.Arrays.fill(state, (byte) 0);
            size = 0;
        }

        int get(int var, int low, int high) {
            int i = mix(var, low, high) & mask;
            while (state[i] != 0) {
                if (vars[i] == var && lows[i] == low && highs[i] == high) return vals[i];
                i = (i + 1) & mask;
            }
            return ABSENT;
        }

        void put(int var, int low, int high, int val) {
            if (size * 2 >= vars.length) grow();
            int i = mix(var, low, high) & mask;
            while (state[i] != 0) {
                if (vars[i] == var && lows[i] == low && highs[i] == high) {
                    vals[i] = val;
                    return;
                }
                i = (i + 1) & mask;
            }
            state[i] = 1;
            vars[i] = var;
            lows[i] = low;
            highs[i] = high;
            vals[i] = val;
            size++;
        }

        private void grow() {
            int[] ov = vars, ol = lows, oh = highs, oval = vals;
            byte[] os = state;
            int ncap = vars.length << 1;
            vars = new int[ncap];
            lows = new int[ncap];
            highs = new int[ncap];
            vals = new int[ncap];
            state = new byte[ncap];
            mask = ncap - 1;
            size = 0;
            for (int i = 0; i < ov.length; i++) {
                if (os[i] != 0) put(ov[i], ol[i], oh[i], oval[i]);
            }
        }

        private static int mix(int var, int low, int high) {
            int h = var;
            h ^= low + 0x9e3779b9 + (h << 6) + (h >>> 2);
            h ^= high + 0x9e3779b9 + (h << 6) + (h >>> 2);
            return h;
        }
    }
}
