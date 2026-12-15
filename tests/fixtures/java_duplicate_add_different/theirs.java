package shop;

import java.util.List;

public class Cart {
    private int items = 0;

    public int size() {
        return items;
    }

    public boolean isEmpty() {
        return size() == 0;
    }
}
