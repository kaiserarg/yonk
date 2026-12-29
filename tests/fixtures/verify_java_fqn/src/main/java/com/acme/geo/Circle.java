package com.acme.geo;

public class Circle {
    private final double r;

    public Circle(double r) {
        this.r = r;
    }

    public double area() {
        return com.acme.util.MathUtil.PI * com.acme.util.MathUtil.square(r);
    }
}
