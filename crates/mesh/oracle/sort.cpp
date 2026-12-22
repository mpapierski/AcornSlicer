// SPDX-License-Identifier: AGPL-3.0-only
// Prints what std::sort of the SDK does to keys with ties, for
// tests/golden/sort.txt. Build with the SDK of the installed app.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <numeric>
#include <vector>

struct Random {
    uint64_t state;
    explicit Random(uint64_t seed) : state(seed * 0x9e3779b97f4a7c15 ^ 0x123456789abcdef1) {}
    int below(int n)
    {
        state = state * 6364136223846793005 + 1442695040888963407;
        return int((state >> 33) % n);
    }
};

static uint64_t order(const std::vector<int> &keys)
{
    std::vector<int> by(keys.size());
    std::iota(by.begin(), by.end(), 0);
    std::sort(by.begin(), by.end(), [&](int a, int b) { return keys[a] < keys[b]; });
    uint64_t hash = 0xcbf29ce484222325;
    for (int i : by)
        for (int k = 0; k < 4; ++k)
            hash = (hash ^ (uint32_t(i) >> 8 * k & 255)) * 0x100000001b3;
    return hash;
}

// M. D. McIlroy, A Killer Adversary for Quicksort. The keys that force the
// worst case, which ends in the heap sort. Halved, so that they have ties.
static std::vector<int> killer(int n)
{
    int solid = 0, candidate = 0;
    std::vector<int> value(n, n - 1), by(n);
    std::iota(by.begin(), by.end(), 0);
    std::sort(by.begin(), by.end(), [&](int x, int y) {
        if (value[x] == n - 1 && value[y] == n - 1)
            value[x == candidate ? x : y] = solid++;
        if (value[x] == n - 1)
            candidate = x;
        else if (value[y] == n - 1)
            candidate = y;
        return value[x] < value[y];
    });
    for (int &v : value)
        v /= 2;
    return value;
}

int main()
{
    for (int n : {2, 3, 4, 5, 6, 7, 23, 24, 25, 60, 127, 128, 129, 130, 500, 5000})
        for (int distinct : {1, 2, 5, 40, 1000000})
            for (int runs : {0, 1}) {
                Random random(n * 7 + distinct + runs);
                std::vector<int> keys(n);
                for (int &k : keys)
                    k = random.below(distinct);
                if (runs) // mostly ordered input takes other shortcuts
                    std::stable_sort(keys.begin(), keys.begin() + n * 3 / 4);
                printf("%016llx %d %d %d\n", (unsigned long long) order(keys), n, distinct, runs);
            }
    for (int n : {200, 1000}) {
        auto keys = killer(n);
        printf("%016llx killer", (unsigned long long) order(keys));
        for (int k : keys)
            printf(" %d", k);
        printf("\n");
    }
}
