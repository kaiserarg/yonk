package shop;

public class Cart {
    private int items = 0;

    public void add(int n) {
        if (n < 0) {
            throw new IllegalArgumentException("n");
        }
        items += n;
    }

    public int total(int price) {
        int sum = items * price;
        return sum;
    }
}
