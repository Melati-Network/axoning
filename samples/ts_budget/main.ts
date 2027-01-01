import { netBudget, sumQuarter } from "./calc.ts";
import { emitMetric } from "./report.ts";

function main(): number {
    const net: number = netBudget(500, 10);
    const q: number = sumQuarter(3);
    emitMetric("net", net);
    emitMetric("quarter", q);
    return 0;
}

process.exit(main());
