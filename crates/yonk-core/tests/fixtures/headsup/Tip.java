package store;

import java.util.HashMap;
import java.util.Map;

public class Cart {
    public long version;
    private final Map<String, Integer> items = new HashMap<>();

    public Cart() {}

    public void add(String sku, int price, int qty) {
        items.put(sku, price * qty);
    }

    public long total() {
        long t = 0;
        for (int p : items.values()) {
            t += p;
        }
        return t;
    }

    void clear() {
        items.clear();
    }
}
