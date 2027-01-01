function applyDiscount(price, pct) {
    return price - (price * pct) / 100;
}

function sumUnits(count) {
    let total = 0;
    for (let i = 0; i < count; i++) {
        total += i + 1;
    }
    return total;
}

module.exports = { applyDiscount, sumUnits };
