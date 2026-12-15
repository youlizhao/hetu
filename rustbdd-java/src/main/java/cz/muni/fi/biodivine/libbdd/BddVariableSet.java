// Corresponds to: biodivine-lib-bdd/src/_impl_bdd_variable_set.rs
package cz.muni.fi.biodivine.libbdd;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

public final class BddVariableSet {
    public final int numVars;
    public final List<String> varNames;
    public final Map<String, Integer> varIndexMapping;

    private BddVariableSet(int numVars, List<String> varNames, Map<String, Integer> mapping) {
        this.numVars = numVars;
        this.varNames = varNames;
        this.varIndexMapping = mapping;
    }

    static BddVariableSet fromNames(List<String> names) {
        Map<String, Integer> m = new HashMap<String, Integer>();
        List<String> copy = new ArrayList<String>(names);
        for (int i = 0; i < copy.size(); ++i) {
            m.put(copy.get(i), Integer.valueOf(i));
        }
        return new BddVariableSet(copy.size(), copy, m);
    }

    public static BddVariableSet newAnonymous(int numVars) {
        if (numVars >= 0xfffe) throw new IllegalArgumentException("Too many BDD variables.");
        List<String> names = new ArrayList<String>(numVars);
        Map<String, Integer> m = new HashMap<String, Integer>();
        for (int i = 0; i < numVars; ++i) {
            String n = "x_" + i;
            names.add(n);
            m.put(n, Integer.valueOf(i));
        }
        return new BddVariableSet(numVars, names, m);
    }

    public static BddVariableSet create(List<String> vars) {
        if (vars.size() >= 0xfffe) throw new IllegalArgumentException("Too many BDD variables.");
        return fromNames(vars);
    }

    public int numVars() {
        return numVars;
    }

    public BddVariable varByName(String name) {
        Integer idx = varIndexMapping.get(name);
        return idx == null ? null : new BddVariable(idx.intValue());
    }

    public List<BddVariable> variables() {
        List<BddVariable> out = new ArrayList<BddVariable>(numVars);
        for (int i = 0; i < numVars; ++i) out.add(new BddVariable(i));
        return out;
    }

    public String nameOf(BddVariable variable) {
        return varNames.get(variable.id);
    }

    public Bdd mkTrue() {
        return Bdd.mkTrue(numVars);
    }

    public Bdd mkFalse() {
        return Bdd.mkFalse(numVars);
    }

    public Bdd mkVar(BddVariable var) {
        return Bdd.mkVar(numVars, var);
    }

    public Bdd mkNotVar(BddVariable var) {
        return Bdd.mkNotVar(numVars, var);
    }

    public Bdd mkLiteral(BddVariable var, boolean value) {
        return Bdd.mkLiteral(numVars, var, value);
    }

    public Bdd mkVarByName(String var) {
        BddVariable v = varByName(var);
        if (v == null) throw new IllegalArgumentException("Variable is not known in this set.");
        return mkVar(v);
    }

    public Bdd mkNotVarByName(String var) {
        BddVariable v = varByName(var);
        if (v == null) throw new IllegalArgumentException("Variable is not known in this set.");
        return mkNotVar(v);
    }

    /** Corresponds to BddVariableSet::mk_conjunctive_clause */
    public Bdd mkConjunctiveClause(BddPartialValuation clause) {
        Bdd result = mkTrue();
        for (int index = clause.values.size() - 1; index >= 0; --index) {
            Boolean bit = clause.values.get(index);
            if (bit == null) continue;
            if (index >= numVars) throw new IllegalArgumentException("bad var");
            BddVariable variable = new BddVariable(index);
            boolean value = bit.booleanValue();
            BddNode node = value
                    ? BddNode.mkNode(variable, BddPointer.zero(), result.rootPointer())
                    : BddNode.mkNode(variable, result.rootPointer(), BddPointer.zero());
            result.pushNode(node);
        }
        return result;
    }

    public Bdd mkDisjunctiveClause(BddPartialValuation clause) {
        if (clause.isEmpty()) return mkFalse();
        Bdd result = mkTrue();
        BddPointer shadowRoot = BddPointer.zero();
        for (int index = clause.values.size() - 1; index >= 0; --index) {
            Boolean bit = clause.values.get(index);
            if (bit == null) continue;
            BddVariable variable = new BddVariable(index);
            boolean value = bit.booleanValue();
            BddNode node = value
                    ? BddNode.mkNode(variable, shadowRoot, BddPointer.one())
                    : BddNode.mkNode(variable, BddPointer.one(), shadowRoot);
            result.pushNode(node);
            shadowRoot = result.rootPointer();
        }
        return result;
    }
}
