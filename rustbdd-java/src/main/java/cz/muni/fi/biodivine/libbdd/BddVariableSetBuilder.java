// Corresponds to: biodivine-lib-bdd/src/_impl_bdd_variable_set_builder.rs
package cz.muni.fi.biodivine.libbdd;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

public final class BddVariableSetBuilder {
    private final List<String> varNames = new ArrayList<String>();
    private final Set<String> varNamesSet = new HashSet<String>();

    private static final char[] NOT_IN_VAR_NAME =
            new char[] {'!', '&', '|', '^', '=', '<', '>', '(', ')', '?', ':'};

    public static BddVariableSetBuilder create() {
        return new BddVariableSetBuilder();
    }

    private static boolean invalidName(String name) {
        for (int i = 0; i < name.length(); ++i) {
            char c = name.charAt(i);
            for (char bad : NOT_IN_VAR_NAME) {
                if (c == bad) return true;
            }
        }
        return false;
    }

    public BddVariable makeVariable(String name) {
        if (varNames.size() >= 0xfffe) throw new IllegalStateException("Too many BDD variables.");
        if (varNamesSet.contains(name)) throw new IllegalStateException("BDD variable already exists.");
        if (invalidName(name)) throw new IllegalArgumentException("Variable name is invalid.");
        varNamesSet.add(name);
        varNames.add(name);
        return new BddVariable(varNames.size() - 1);
    }

    public List<BddVariable> makeVariables(List<String> names) {
        List<BddVariable> out = new ArrayList<BddVariable>(names.size());
        for (String n : names) out.add(makeVariable(n));
        return out;
    }

    public BddVariableSet build() {
        return BddVariableSet.fromNames(varNames);
    }
}
