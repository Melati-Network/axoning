public class Main {
    public static void main(String[] args) {
        Order first = new Order("  keyboard ", 2, 40);
        Order second = new Order("mouse", 3, 15);
        int raw = first.subtotal() + second.subtotal();
        int net = Pricing.finalTotal(raw);
        System.out.println(Pricing.formatReceipt(first.item, net));
        System.out.println("discount=" + String.valueOf(Pricing.discountPercent(raw)));
    }
}
