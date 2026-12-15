package shop;

import java.util.List;

public class Cart {
    private final List<Item> items;

    public Cart(List<Item> items) {
        this.items = items;
    }

    public int count() {
        return items.size();
    }

    static class Item {
        static String label() {
            return "item";
        }
    }
}
