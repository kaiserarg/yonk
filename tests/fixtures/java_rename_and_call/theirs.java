package shop;

public class Cart {
    private int items = 0;

    public int count() {
        return items;
    }

    public int total(int price) {
        return items * price;
    }

    public String receipt(int price) {
        return "Total: " + total(price);
    }
}
