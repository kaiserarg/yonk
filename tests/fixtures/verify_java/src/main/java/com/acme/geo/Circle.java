package com.acme.geo;

import com.acme.util.MathUtil;

public class Circle {
    double r = 1;

    public double area() {
        return 3 * MathUtil.square(r);
    }
}
