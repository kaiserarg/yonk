package com.acme.app;

import static com.acme.util.MathUtil.square;

import com.acme.geo.Square;
import org.junit.jupiter.api.Test;

class ShapesSpec {
    @Test
    void squareSide() {
        square(new Square().side());
    }
}
