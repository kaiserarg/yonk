package com.acme.app;

class ShoutTest {
    @org.junit.jupiter.api.Test
    void shouts() {
        String s = com.acme.util.Strings.shout("a");
        java.util.Objects.requireNonNull(s);
    }
}
