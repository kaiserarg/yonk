package com.acme.app;

class CircleTest {
    @org.junit.jupiter.api.Test
    void area() {
        com.acme.geo.Circle c = new com.acme.geo.Circle(1);
        java.util.List<com.acme.geo.Circle> all = java.util.List.of(c);
        all.get(0).area();
    }
}
