public class Pricing {
    public static int discountPercent(int subtotal) {
        if (subtotal >= 100) {
            return 10;
        }
        return 0;
    }

    public static int finalTotal(int subtotal) {
        int pct = discountPercent(subtotal);
        return subtotal - (subtotal * pct / 100);
    }

    public static String formatReceipt(String item, int finalPrice) {
        String clean = item.trim().toUpperCase();
        return clean + ":" + String.valueOf(finalPrice);
    }
}
