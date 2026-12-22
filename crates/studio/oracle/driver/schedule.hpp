// SPDX-License-Identifier: AGPL-3.0-or-later
// Studio slices the triangles in parallel and appends to the layers under a mutex, so the order of
// a layer's lines depends on the threads. This stands in for one such order, chosen by a seed.
#pragma once

#include <cstddef>
#include <string>
#include <vector>

namespace oracle {

void set_schedule(unsigned seed);
// False if a seed was set and nothing asked for an order.
bool schedule_used();
// An order in which threads could have reached the triangles; empty without a seed.
std::vector<int> face_order(int faces);

// "LAYER:LOOP,...": floating_loops records, counted from 0 in their layer, whose freed points
// another thread had reused before Studio read them, so that the result came out the other way.
void set_flips(const std::string &list);
// Counts the loops of the layer; true if this one is listed.
bool flip_loop(int layer);
// Listed loops that did not occur.
size_t flips_left();

} // namespace oracle
