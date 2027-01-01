public class Order {
    public String item;
    public int qty;
    public int unitPrice;

    public Order(String item, int qty, int unitPrice) {
        this.item = item;
        this.qty = qty;
        this.unitPrice = unitPrice;
    }

    public int subtotal() {
        return this.qty * this.unitPrice;
    }
}
