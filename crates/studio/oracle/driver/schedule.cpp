// SPDX-License-Identifier: AGPL-3.0-or-later
#include "schedule.hpp"

#include <algorithm>
#include <map>
#include <mutex>
#include <random>
#include <set>
#include <sstream>
#include <stdexcept>
#include <utility>

namespace oracle {
namespace {
unsigned seed  = 0;
bool     used  = false;
unsigned calls = 0;

std::mutex                    flip_mutex;
std::map<int, int>            loops;
std::set<std::pair<int, int>> flips;
} // namespace

void set_schedule(unsigned value) { seed = value; }
bool schedule_used() { return seed == 0 || used; }

std::vector<int> face_order(int faces)
{
    if (seed == 0)
        return {};
    used = true;
    std::seed_seq mix{seed, calls++};
    std::mt19937  random(mix);
    auto          pick = [&random](size_t n) { return size_t(random() % n); };

    // Every thread walks up a contiguous range; a free one takes any range that is left.
    const size_t                     threads = 2 + pick(9);
    const int                        size    = std::max(1, faces / int(4 * threads));
    std::vector<std::pair<int, int>> ranges, running;
    for (int begin = 0; begin < faces; begin += size)
        ranges.emplace_back(begin, std::min(faces, begin + size));
    const size_t burst = 1 + pick(size_t(size));

    std::vector<int> order;
    order.reserve(size_t(faces));
    while (!ranges.empty() || !running.empty()) {
        while (running.size() < threads && !ranges.empty()) {
            const size_t i = pick(ranges.size());
            running.push_back(ranges[i]);
            ranges.erase(ranges.begin() + i);
        }
        const size_t i = pick(running.size());
        for (size_t steps = 1 + pick(burst); steps > 0 && running[i].first < running[i].second; --steps)
            order.push_back(running[i].first++);
        if (running[i].first == running[i].second)
            running.erase(running.begin() + i);
    }
    return order;
}

void set_flips(const std::string &list)
{
    std::istringstream in(list);
    for (std::string item; std::getline(in, item, ',');) {
        const size_t colon = item.find(':');
        if (colon == std::string::npos)
            throw std::invalid_argument("--flip-loops wants LAYER:LOOP,...");
        flips.emplace(std::stoi(item.substr(0, colon)), std::stoi(item.substr(colon + 1)));
    }
}

bool flip_loop(int layer)
{
    if (flips.empty())
        return false;
    std::lock_guard<std::mutex> lock(flip_mutex);
    return flips.erase({layer, loops[layer]++}) > 0;
}

size_t flips_left() { return flips.size(); }

} // namespace oracle
