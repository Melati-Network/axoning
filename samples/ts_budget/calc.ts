export function netBudget(total: number, taxPct: number): number {
    return total - (total * taxPct) / 100;
}

export function sumQuarter(months: number): number {
    let acc: number = 0;
    for (let i: number = 0; i < months; i++) {
        acc += (i + 1) * 10;
    }
    return acc;
}
