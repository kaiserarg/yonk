package com.example.geo;

import java.util.List;
import java.util.Map;

/**
 * Geometry helpers.
 */
@Deprecated
public class Shapes extends Object implements Comparable<Shapes> {
    public static final double PI = 3.14159;

    // Instances created.
    private static int count = 0, other;

    static {
        count = 0;
    }

    public Shapes() {
        count++;
    }

    /** Area of a circle. */
    @Override
    public double area(double r) {
        return PI * r * r;
    }

    public double area(double w, double h) {
        return w * h;
    }

    enum Kind { ROUND, SQUARE }

    static class Point {
        int x, y;
    }

    public int compareTo(Shapes o) { return 0; }
}

enum Color {
    RED("#f00"),
    // Grass.
    GREEN("#0f0");

    private final String hex;

    Color(String hex) {
        this.hex = hex;
    }

    String hex() {
        return hex;
    }
}

interface Shape {
    int SIDES = 0;

    double area();

    default String name() {
        return "shape";
    }
}

record Pair<A, B>(A first, B second) {
    Pair {
        java.util.Objects.requireNonNull(first);
    }

    Pair<B, A> swap() {
        return new Pair<>(second, first);
    }
}

@interface Marker {
    String value() default "";
}
