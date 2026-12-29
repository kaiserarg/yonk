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
        final String sku;
        final int cents;

        Item(String sku, int cents) {
            this.sku = sku;
            this.cents = cents;
        }

        int price() {
            return cents;
        }

        boolean isFree() {
            return cents == 0;
        }

        String label() {
            return sku + " @ " + cents;
        }
    }
}
