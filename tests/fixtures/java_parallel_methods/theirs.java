package shop;

import java.util.List;

public class Cart {
    private int items = 0;

    public int size() {
        return items;
    }

    public void clear() {
        items = 0;
    }
}
