package store;

import java.util.HashMap;
import java.util.Map;

public class Cart {
    public int version;
    private final Map<String, Integer> items = new HashMap<>();

    public Cart() {}

    public void add(String sku, int price) {
        items.put(sku, price);
    }

    public int total() {
        int t = 0;
        for (int p : items.values()) {
            t += p;
        }
        return t;
    }

    public void clear() {
        items.clear();
    }

    public int legacyTotal() {
        return items.values().stream().mapToInt(Integer::intValue).sum();
    }
}
