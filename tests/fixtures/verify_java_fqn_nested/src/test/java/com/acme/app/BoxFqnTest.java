package com.acme.app;

class BoxFqnTest {
    @org.junit.jupiter.api.Test
    void size() {
        com.acme.geo.Shapes.Box b = new com.acme.geo.Shapes.Box();
        b.size();
    }
}
