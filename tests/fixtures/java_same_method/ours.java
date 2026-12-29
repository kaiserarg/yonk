package shop;

public class Cart {
    private int items = 0;

    public void add(int n) {
        items += n;
    }

    public int total(int price) {
        return items * price * 2;
    }
}
