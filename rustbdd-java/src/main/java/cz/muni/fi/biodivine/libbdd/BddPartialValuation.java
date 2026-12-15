// Corresponds to: biodivine-lib-bdd/src/_impl_bdd_partial_valuation.rs
package cz.muni.fi.biodivine.libbdd;

import java.util.ArrayList;
import java.util.List;

/**
 * Partial assignment: index i holds value of variable i, or null if unset.
 */
public final class BddPartialValuation {
    /** null = unset */
    public final List<Boolean> values = new ArrayList<Boolean>();

    public static BddPartialValuation empty() {
        return new BddPartialValuation();
    }

    public boolean isEmpty() {
        for (Boolean v : values) {
            if (v != null) return false;
        }
        return true;
    }

    public int cardinality() {
        int c = 0;
        for (Boolean v : values) {
            if (v != null) c++;
        }
        return c;
    }

    public BddVariable lastFixedVariable() {
        for (int i = values.size() - 1; i >= 0; --i) {
            if (values.get(i) != null) return new BddVariable(i);
        }
        return null;
    }

    public static BddPartialValuation fromValues(List<VarValue> vals) {
        BddPartialValuation r = empty();
        for (VarValue vv : vals) {
            r.setValue(vv.var, vv.value);
        }
        return r;
    }

    public List<VarValue> toValues() {
        List<VarValue> out = new ArrayList<VarValue>();
        for (int i = 0; i < values.size(); ++i) {
            Boolean v = values.get(i);
            if (v != null) out.add(new VarValue(new BddVariable(i), v));
        }
        return out;
    }

    public Boolean getValue(BddVariable id) {
        if (id.id < values.size()) return values.get(id.id);
        return null;
    }

    public boolean hasValue(BddVariable id) {
        return getValue(id) != null;
    }

    public void setValue(BddVariable id, boolean value) {
        while (values.size() <= id.id) values.add(null);
        values.set(id.id, Boolean.valueOf(value));
    }

    public void unsetValue(BddVariable id) {
        while (values.size() <= id.id) values.add(null);
        values.set(id.id, null);
    }

    public boolean extendsValuation(BddPartialValuation valuation) {
        for (int varId = 0; varId < valuation.values.size(); ++varId) {
            BddVariable var = new BddVariable(varId);
            Boolean expected = valuation.getValue(var);
            if (expected != null) {
                Boolean got = getValue(var);
                if (got == null || !got.equals(expected)) return false;
            }
        }
        return true;
    }

    /** Pair used by fromValues / toValues. */
    public static final class VarValue {
        public final BddVariable var;
        public final boolean value;

        public VarValue(BddVariable var, boolean value) {
            this.var = var;
            this.value = value;
        }
    }
}
