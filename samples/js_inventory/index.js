const { applyDiscount, sumUnits } = require("./pricing");
const { formatBanner } = require("./formatter");

function main() {
    const net = applyDiscount(200, 15);
    const units = sumUnits(5);
    formatBanner("net", net);
    formatBanner("units", units);
    return 0;
}

process.exit(main());
