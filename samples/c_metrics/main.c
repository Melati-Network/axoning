#include <stdio.h>
#include "stats.h"

int main() {
    int w = weighted_sum(7, 10);
    int t = tri_number(6);
    printf("weighted=%d\n", w);
    printf("tri=%d\n", t);
    return 0;
}
