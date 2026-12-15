package cz.muni.fi.biodivine.libbdd;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.List;
import org.junit.jupiter.api.Test;

class BddSmokeTest {
    @Test
    void andOrNot() {
        BddVariableSetBuilder b = BddVariableSetBuilder.create();
        BddVariable x = b.makeVariable("x");
        BddVariable y = b.makeVariable("y");
        BddVariableSet vs = b.build();

        Bdd bx = vs.mkVar(x);
        Bdd by = vs.mkVar(y);
        Bdd and = bx.and(by);
        Bdd or = bx.or(by);

        assertFalse(and.isFalse() || and.isTrue());
        assertFalse(or.isFalse() || or.isTrue());
        assertTrue(bx.and(bx.not()).isFalse());
        assertTrue(bx.or(bx.not()).isTrue());
        assertEquals(bx, bx.not().not());
    }

    @Test
    void conjunctiveClause() {
        BddVariableSetBuilder b = BddVariableSetBuilder.create();
        BddVariable x = b.makeVariable("x");
        BddVariable y = b.makeVariable("y");
        BddVariableSet vs = b.build();

        Bdd clause = vs.mkConjunctiveClause(BddPartialValuation.fromValues(List.of(
                new BddPartialValuation.VarValue(x, true),
                new BddPartialValuation.VarValue(y, false))));
        assertEquals(vs.mkVar(x).and(vs.mkVar(y).not()), clause);
    }
}
