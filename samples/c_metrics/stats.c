#include "stats.h"

int weighted_sum(int a, int b) {
    return a * 3 + b * 2;
}

int tri_number(int n) {
    int acc = 0;
    for (int i = 0; i < n; i++) {
        acc += i + 1;
    }
    return acc;
}
