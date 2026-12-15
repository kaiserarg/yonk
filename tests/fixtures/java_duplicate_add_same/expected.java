package shop;

import java.util.List;

public class Cart {
    private int items = 0;

    public int size() {
        return this.items;
    }

    public boolean isEmpty() {
        return items == 0;
    }
}
