// SPDX-License-Identifier: AGPL-3.0-only
//! Keep alternative orders local. The plate search sees only directed
//! endpoints and prices, never path geometry or transfer policy.
use super::{
    Candidate, Fill, LocalOrder, LocalPath, OrderPaths, Schedule, Visit, islands, squared,
    travel_length,
};
use crate::{LayerPort, LayerStack, Placement, Point, WallNesting};
use pipeline::{Artifact, Port, Result, Stage};

const LIMIT: usize = 8;

/// Local coordinates in micrometres. Round each *sum* to nanometres for
/// deterministic keys and comparisons, preserving sub-grid distances.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct RouteCost {
    pub entry: Point,
    pub exit: Point,
    pub internal_nm: u64,
}

fn distance(a: Point, b: Point) -> u64 {
    ((squared(a, b) as f64).sqrt() * 1000.).round() as u64
}

#[derive(Hash)]
pub struct RouteCandidates {
    /// Index zero always holds the previous fixed-endpoint order. An empty
    /// layer retains that empty order for assembly and has no priced visit.
    pub orders: Vec<Artifact<LocalOrder>>,
    pub costs: Artifact<Vec<RouteCost>>,
    /// Local search provenance. The plate search reads only `costs`.
    pub kinds: Vec<RouteKind>,
}

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub enum RouteKind {
    Baseline,
    Endpoints,
    Islands,
}

#[derive(Hash)]
pub(crate) struct BuildRoutes;

impl Stage for BuildRoutes {
    type Input = (Artifact<LocalOrder>, Artifact<super::RoutingInput>);
    type Output = RouteCandidates;
    const NAME: &'static str = "Route candidates";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        format!("Up to {LIMIT} local orders · endpoints and whole islands")
    }
    fn run(&self, (order, inputs): &Self::Input) -> Result<RouteCandidates> {
        let (paths, layout) = &**inputs;
        let (tree, starts) = &**layout;
        let base: Vec<_> = order
            .iter()
            .map(|&p| Candidate::new(p, paths, starts))
            .collect();
        let mut orders = vec![order.clone()];
        let mut costs = Vec::new();
        let mut kinds = Vec::new();
        if !base.is_empty() {
            let heads = edge(&base, &paths.solids, tree, true);
            let mut tails = edge(&base, &paths.solids, tree, false);
            if !paths.gaps.paths.is_empty() {
                gap_exits(&base, &mut tails);
            }
            let groups = islands::groups(&base, &paths.walls, tree);
            let mut trials = alternatives(&base, &heads, &tails);
            if let Some(groups) = &groups {
                islands::tours(groups, |slices, length| {
                    trials.push(Trial {
                        cost: RouteCost {
                            entry: slices[0][0].start,
                            exit: slices.last().unwrap().last().unwrap().end,
                            internal_nm: (length * 1000.).round() as u64,
                        },
                        spans: Spans::Islands(slices),
                    });
                });
            }
            for i in shortlist(&trials) {
                let t = &trials[i];
                costs.push(t.cost);
                kinds.push(match t.spans {
                    Spans::Islands(_) => RouteKind::Islands,
                    Spans::Ends(_) if i == 0 => RouteKind::Baseline,
                    Spans::Ends(_) => RouteKind::Endpoints,
                });
                if i != 0 {
                    orders.push(Artifact::new(t.paths().map(|p| p.path).collect()));
                }
            }
        }
        Ok(RouteCandidates {
            orders,
            costs: Artifact::new(costs),
            kinds,
        })
    }
    fn bytes(out: &RouteCandidates) -> usize {
        out.orders.capacity() * size_of::<Artifact<LocalOrder>>()
            + out
                .orders
                .iter()
                .map(|o| OrderPaths::bytes(o))
                .sum::<usize>()
            + out.costs.capacity() * size_of::<RouteCost>()
            + out.kinds.capacity() * size_of::<RouteKind>()
    }
}

// Vary only a contiguous run at the edge of a visit. No wall crosses fill,
// no open solid crosses a pass or trimmed loop, and bridges and skins keep
// their raster order. With uncertain containment keep the baseline walls.
fn edge(
    base: &[Candidate],
    solids: &crate::SolidPaths,
    tree: &WallNesting,
    prefix: bool,
) -> Vec<Vec<Candidate>> {
    let edge = |i| {
        if prefix {
            base[i]
        } else {
            base[base.len() - 1 - i]
        }
    };
    let eligible = |p: Candidate| {
        !p.fixed_gap
            && match (edge(0).path, p.path) {
                (LocalPath::Wall { .. }, LocalPath::Wall { .. }) => !tree.roots.is_empty(),
                (
                    LocalPath::Line {
                        fill: Fill::Sparse | Fill::Gap,
                        ..
                    },
                    LocalPath::Line {
                        fill: Fill::Sparse | Fill::Gap,
                        ..
                    },
                ) => true,
                (
                    LocalPath::Line {
                        fill: Fill::Solid,
                        index: a,
                        ..
                    },
                    LocalPath::Line {
                        fill: Fill::Solid,
                        index: b,
                        ..
                    },
                ) => {
                    let solids = &solids.paths;
                    solids[a].reversible()
                        && solids[b].reversible()
                        && solids[a].pass == solids[b].pass
                }
                _ => false,
            }
    };
    let n = (0..base.len().min(islands::EXACT_LIMIT))
        .take_while(|&i| eligible(edge(i)))
        .count();
    if n == 0 || (n == 1 && matches!(edge(0).path, LocalPath::Wall { .. })) {
        return Vec::new();
    }
    let neighbour = (n < base.len()).then(|| if prefix { edge(n).start } else { edge(n).end });
    let span = if prefix {
        &base[..n]
    } else {
        &base[base.len() - n..]
    };
    islands::boundary(span, tree, neighbour, prefix)
}

// An island may finish with one of its earlier gap paths. Expose both
// endpoints to plate selection without moving walls or reordering any
// other fill. Bound the copied suffix independently of layer size.
fn gap_exits(base: &[Candidate], tails: &mut Vec<Vec<Candidate>>) {
    let n = base.len();
    let mut in_run = true;
    for i in (n.saturating_sub(128)..n).rev() {
        let LocalPath::Line { fill, .. } = base[i].path else {
            break;
        };
        if fill == Fill::ThinWall {
            break;
        }
        if fill != Fill::Gap || base[i].fixed_gap {
            in_run &= fill == Fill::Sparse;
            continue;
        }
        // The free-end subset search already covers an all-chain suffix.
        if in_run && n - i <= islands::EXACT_LIMIT {
            continue;
        }
        let mut tail = base[i + 1..].to_vec();
        let mut p = base[i];
        tail.push(p);
        tails.push(tail.clone());
        p.reverse();
        *tail.last_mut().unwrap() = p;
        tails.push(tail);
    }
}

// Keep only references until the list is pruned. Score a long unchanged
// middle once, even when both ends have many alternatives.
enum Spans<'a> {
    Ends([&'a [Candidate]; 3]),
    Islands(Vec<&'a [Candidate]>),
}
struct Trial<'a> {
    spans: Spans<'a>,
    cost: RouteCost,
}
impl Trial<'_> {
    fn paths(&self) -> impl Iterator<Item = &Candidate> {
        let spans = match &self.spans {
            Spans::Ends(s) => s.as_slice(),
            Spans::Islands(s) => s.as_slice(),
        };
        spans.iter().flat_map(|s| s.iter())
    }
}

fn alternatives<'a>(
    base: &'a [Candidate],
    heads: &'a [Vec<Candidate>],
    tails: &'a [Vec<Candidate>],
) -> Vec<Trial<'a>> {
    let n = base.len();
    let original = travel_length(base);
    let mut trials = Vec::new();
    for head in std::iter::once(&[][..]).chain(heads.iter().map(Vec::as_slice)) {
        for tail in std::iter::once(&[][..]).chain(tails.iter().map(Vec::as_slice)) {
            let (a, b) = (head.len(), n - tail.len());
            if a > b {
                continue;
            }
            let slices = [head, &base[a..b], tail];
            let entry = slices.iter().find_map(|s| s.first()).unwrap().start;
            let exit = slices.iter().rev().find_map(|s| s.last()).unwrap().end;
            let mut internal = original;
            if a == b {
                internal = travel_length(head) + travel_length(tail);
                if let (Some(p), Some(q)) = (head.last(), tail.first()) {
                    internal += (squared(p.end, q.start) as f64).sqrt();
                }
            } else {
                if let Some(last) = head.last() {
                    internal += travel_length(head)
                        + (squared(last.end, base[a].start) as f64).sqrt()
                        - travel_length(&base[..=a]);
                }
                if let Some(first) = tail.first() {
                    internal += travel_length(tail)
                        + (squared(base[b - 1].end, first.start) as f64).sqrt()
                        - travel_length(&base[b - 1..]);
                }
            }
            let cost = RouteCost {
                entry,
                exit,
                internal_nm: (internal * 1000.).round() as u64,
            };
            trials.push(Trial {
                spans: Spans::Ends(slices),
                cost,
            });
        }
    }
    trials
}

// Keep the baseline and the best local solution. Fill remaining places
// with distinct useful endpoints. By the triangle inequality, a trial
// can save at most the two endpoint displacements plus its interior
// saving against *each* retained route, regardless of its neighbours.
fn shortlist(trials: &[Trial<'_>]) -> Vec<usize> {
    let mut keep = vec![0];
    let mut remaining: Vec<_> = (1..trials.len()).collect();
    remaining.sort_by_key(|&i| trials[i].cost.internal_nm);
    while keep.len() < LIMIT {
        let added = trials[*keep.last().unwrap()].cost;
        remaining.retain(|&i| {
            let c = trials[i].cost;
            (c.entry, c.exit) != (added.entry, added.exit) || c.internal_nm < added.internal_nm
        });
        if remaining.is_empty() {
            break;
        }
        let next = if keep.len() == 1 || remaining.len() + keep.len() <= LIMIT {
            0
        } else {
            remaining
                .iter()
                .enumerate()
                .min_by_key(|&(_, &i)| {
                    let c = trials[i].cost;
                    let bound = keep
                        .iter()
                        .map(|&j| {
                            let k = trials[j].cost;
                            i128::from(k.internal_nm)
                                + i128::from(distance(c.entry, k.entry))
                                + i128::from(distance(c.exit, k.exit))
                        })
                        .min()
                        .unwrap();
                    i128::from(c.internal_nm) - bound
                })
                .unwrap()
                .0
        };
        keep.push(remaining.remove(next));
    }
    keep
}

#[derive(Clone, Copy, Debug, Hash, Default, PartialEq, Eq)]
pub struct RouteDecision {
    pub candidate: usize,
    pub incoming_nm: u64,
    pub cumulative_nm: u128,
}

#[derive(Hash)]
pub struct RouteSelection {
    /// One decision per scheduled visit. Outgoing cost is the next incoming cost.
    pub decisions: Vec<RouteDecision>,
    pub baseline_nm: u128,
    by_slot: Vec<Vec<usize>>,
}

impl RouteSelection {
    pub fn total_nm(&self) -> u128 {
        self.decisions.last().map_or(0, |d| d.cumulative_nm)
    }
}

type LayerPrices = Vec<Artifact<Vec<RouteCost>>>;

// A schedule needs membership only. Candidate geometry, prices and
// XY placement can all change without changing this projection, unless
// Studio's route decides on the order of the objects.
pub(crate) fn schedule(
    branches: &[crate::Branch],
    route: Option<&crate::native::RouteBranch>,
    sequence: super::Sequence,
) -> Port<Schedule> {
    let orders = Port::gather(branches.iter().map(|b| b.order.all()).collect());
    let visits = if let Some(route) = route {
        orders.zip(&route.layers).derive("Visits", |(stacks, layers)| {
            let layers = layers.iter().enumerate();
            let visits = layers.flat_map(|(layer, printed)| {
                let layer = crate::LayerId(layer);
                printed.order.iter().map(move |&slot| Visit { slot, layer })
            });
            visits.filter(|visit| !stacks[visit.slot][visit.layer.0].is_empty()).collect()
        })
    } else {
        orders.derive("Visits", |stacks| {
            let mut visits = Schedule::new();
            for (slot, orders) in stacks.iter().enumerate() {
                for (i, order) in orders.iter().enumerate() {
                    if !order.is_empty() {
                        visits.push(Visit {
                            slot,
                            layer: crate::LayerId(i),
                        });
                    }
                }
            }
            visits
        })
    };
    visits.then(sequence)
}

// Omit physical heights, object IDs and absolute origin from the search.
// Round to the deposition grid *before* taking relative positions.
pub(crate) fn build(
    branches: &[crate::Branch],
    placements: &Port<Vec<Placement>>,
    schedule: &Port<Schedule>,
) -> (Option<Port<RouteSelection>>, Vec<LayerPort<LocalOrder>>) {
    let local = branches
        .iter()
        .map(|b| b.route_candidates.as_ref().map(LayerPort::all))
        .collect::<Option<Vec<_>>>();
    let Some(stacks) = local.filter(|v| !v.is_empty()) else {
        return (None, branches.iter().map(|b| b.order.clone()).collect());
    };
    let prices = stacks
        .iter()
        .map(|local| {
            local.derive("Endpoints and costs", |stack| {
                stack
                    .iter()
                    .map(|r| r.costs.clone())
                    .collect::<LayerPrices>()
            })
        })
        .collect();
    let offsets = placements.derive("Relative XY", |placements| {
        let origin = placements[0].offset_um()?;
        placements
            .iter()
            .map(|p| {
                let [x, y] = p.offset_um()?;
                Ok([x - origin[0], y - origin[1]])
            })
            .collect::<Result<Vec<_>>>()
    });
    let selection = Port::gather(prices)
        .zip(&offsets)
        .zip(schedule)
        .then(SelectRoutes);
    // Project only the winning order. Neither a changed price nor another
    // visit's choice enters the key for this layer's infill link checks.
    let orders = stacks
        .iter()
        .enumerate()
        .map(|(slot, local)| {
            local
                .zip(&selection)
                .derive("Selected orders", move |(stack, s)| {
                    let orders = stack
                        .iter()
                        .zip(&s.by_slot[slot])
                        .map(|(r, &index)| r.orders[index].clone())
                        .collect();
                    LayerStack::new(stack.schedule().clone(), orders)
                        .expect("one choice per local layer")
                })
                .layers()
        })
        .collect();
    (Some(selection), orders)
}

#[derive(Hash)]
struct SelectRoutes;

impl Stage for SelectRoutes {
    type Input = (
        Artifact<(
            Artifact<Vec<Artifact<LayerPrices>>>,
            Artifact<Result<Vec<Point>>>,
        )>,
        Artifact<Schedule>,
    );
    type Output = RouteSelection;
    const NAME: &'static str = "Select routes";
    fn settings(&self) -> String {
        "Minimum direct XY across scheduled visits · no wipe, lift or parking".into()
    }
    fn run(&self, (inputs, schedule): &Self::Input) -> Result<RouteSelection> {
        let (prices, offsets) = &**inputs;
        let offsets = offsets.as_ref().map_err(Clone::clone)?;
        if prices.len() != offsets.len() {
            return Err("Placement and route counts differ".into());
        }
        let visits = schedule
            .iter()
            .map(|&Visit { slot, layer }| {
                let costs = prices
                    .get(slot)
                    .and_then(|s| s.get(layer.0))
                    .filter(|c| !c.is_empty())
                    .ok_or("Missing visit routes")?;
                Ok(Placed {
                    costs,
                    offset: offsets[slot],
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let (decisions, baseline_nm) = select(&visits);
        let mut by_slot: Vec<_> = prices.iter().map(|s| vec![0; s.len()]).collect();
        for (visit, d) in schedule.iter().zip(&decisions) {
            by_slot[visit.slot][visit.layer.0] = d.candidate;
        }
        Ok(RouteSelection {
            decisions,
            baseline_nm,
            by_slot,
        })
    }
    fn bytes(out: &RouteSelection) -> usize {
        out.decisions.capacity() * size_of::<RouteDecision>()
            + out.by_slot.capacity() * size_of::<Vec<usize>>()
            + out
                .by_slot
                .iter()
                .map(|s| s.capacity() * size_of::<usize>())
                .sum::<usize>()
    }
}

struct Placed<'a> {
    costs: &'a [RouteCost],
    offset: Point,
}

impl Placed<'_> {
    fn world(&self, [x, y]: Point) -> Point {
        [x + self.offset[0], y + self.offset[1]]
    }

    fn gap(&self, previous: &Self, from: usize, to: usize) -> u64 {
        distance(
            previous.world(previous.costs[from].exit),
            self.world(self.costs[to].entry),
        )
    }
}

// Shortest path through the fixed schedule. All future costs depend only
// on the last candidate. Resolve ties by the earlier predecessor and then
// the earlier final choice, so an equally good baseline always survives.
fn select(visits: &[Placed<'_>]) -> (Vec<RouteDecision>, u128) {
    // Roll the costs. Traceback only needs one predecessor byte per state.
    let mut previous = [0u128; LIMIT];
    let mut parents = vec![[0u8; LIMIT]; visits.len()];
    let mut baseline = 0;
    for (i, visit) in visits.iter().enumerate() {
        let mut row = [0u128; LIMIT];
        baseline += u128::from(visit.costs[0].internal_nm);
        if i > 0 {
            baseline += u128::from(visit.gap(&visits[i - 1], 0, 0));
        }
        for (j, cost) in visit.costs.iter().enumerate() {
            row[j] = u128::from(cost.internal_nm);
            if i > 0 {
                let prev = &visits[i - 1];
                let (total, parent) = (0..prev.costs.len())
                    .map(|k| (previous[k] + u128::from(visit.gap(prev, k, j)), k))
                    .min()
                    .unwrap();
                parents[i][j] = parent as u8;
                row[j] += total;
            }
        }
        previous = row;
    }
    let Some(last) = visits.last() else {
        return (Vec::new(), 0);
    };
    let mut index = (0..last.costs.len()).min_by_key(|&i| previous[i]).unwrap();
    let mut decisions = vec![RouteDecision::default(); visits.len()];
    let mut total = previous[index];
    for i in (0..visits.len()).rev() {
        let parent = usize::from(parents[i][index]);
        let incoming_nm = if i == 0 {
            0
        } else {
            visits[i].gap(&visits[i - 1], parent, index)
        };
        decisions[i] = RouteDecision {
            candidate: index,
            incoming_nm,
            cumulative_nm: total,
        };
        total -= u128::from(incoming_nm) + u128::from(visits[i].costs[index].internal_nm);
        index = parent;
    }
    debug_assert_eq!(total, 0);
    (decisions, baseline)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(a: i64, b: i64, internal_nm: u64) -> RouteCost {
        RouteCost {
            entry: [a, 0],
            exit: [b, 0],
            internal_nm,
        }
    }

    #[test]
    fn only_open_solids_in_the_same_pass_can_supply_alternative_exits() {
        let mut solids = crate::SolidPaths::default();
        let mut paths = Vec::new();
        for (index, (pass, from_loop)) in [(0, false), (1, true), (1, false), (1, false)]
            .into_iter()
            .enumerate()
        {
            let start = [index as i64 * 100, 0];
            let end = [start[0], 500];
            solids.paths.push(crate::SolidPath {
                component: None,
                widths_um: Vec::new(),
                points: vec![start, end],
                width_um: 420,
                pass,
                vertical: true,
                monotonic: false,
                from_loop,
                floating: vec![false],
            });
            paths.push(Candidate {
                fixed_gap: false,
                path: LocalPath::Line {
                    fill: Fill::Solid,
                    index,
                    reverse: false,
                },
                start,
                end,
            });
        }
        let tree = WallNesting::default();
        let suffixes = edge(&paths, &solids, &tree, false);
        assert_eq!(suffixes.len(), 4);
        for tail in suffixes {
            let mut ids = tail
                .iter()
                .map(|p| p.solid_index().unwrap())
                .collect::<Vec<_>>();
            ids.sort_unstable();
            assert_eq!(ids, [2, 3]);
        }
        assert!(edge(&paths[..2], &solids, &tree, false).is_empty());
        solids.paths[1].from_loop = false;
        solids.paths[1].monotonic = true;
        assert!(edge(&paths[..2], &solids, &tree, false).is_empty());
        solids.paths[1].monotonic = false;
        assert!(
            edge(&paths, &solids, &tree, false)
                .iter()
                .all(|t| t.len() == 3)
        );
        for fill in [Fill::Bridge, Fill::InternalBridge, Fill::Bottom, Fill::Top] {
            paths[3].path = LocalPath::Line {
                fill,
                index: 0,
                reverse: false,
            };
            assert!(edge(&paths, &solids, &tree, false).is_empty());
        }
    }

    #[test]
    fn overlapping_free_windows_keep_unique_whole_chains_and_exact_prices() {
        let solids = crate::SolidPaths::default();
        let tree = WallNesting::default();
        let base: Vec<_> = (0..20)
            .map(|i| Candidate {
                fixed_gap: false,
                path: LocalPath::Line {
                    fill: Fill::Sparse,
                    index: i,
                    reverse: false,
                },
                start: [i as i64 * 130, 0],
                end: [i as i64 * 200, 400],
            })
            .collect();
        for n in [1, 6, 12, 18, 20] {
            let paths = &base[..n];
            let heads = edge(paths, &solids, &tree, true);
            let tails = edge(paths, &solids, &tree, false);
            let trials = alternatives(paths, &heads, &tails);
            let retained = shortlist(&trials);
            assert_eq!(retained[0], 0);
            assert_eq!(retained.len(), if n == 1 { 2 } else { LIMIT });
            assert_eq!(shortlist(&trials), retained);
            for t in trials {
                let routed = t.paths().copied().collect::<Vec<_>>();
                let mut ids = routed
                    .iter()
                    .map(|p| match p.path {
                        LocalPath::Line { index, reverse, .. } => {
                            let endpoints = [base[index].start, base[index].end];
                            assert_eq!(p.start, endpoints[usize::from(reverse)]);
                            assert_eq!(p.end, endpoints[usize::from(!reverse)]);
                            index
                        }
                        _ => unreachable!(),
                    })
                    .collect::<Vec<_>>();
                ids.sort_unstable();
                assert_eq!(ids, (0..n).collect::<Vec<_>>());
                assert_eq!(t.cost.entry, routed[0].start);
                assert_eq!(t.cost.exit, routed[n - 1].end);
                assert_eq!(
                    t.cost.internal_nm,
                    (travel_length(&routed) * 1000.).round() as u64
                );
            }
        }
    }

    #[test]
    fn plate_optimum_matches_exhaustive_search_and_can_spend_more_locally() {
        let first = [route(0, 0, 0), route(0, 30, 2_000)];
        let middle = [route(0, 100, 0), route(1, -30, 3_000), route(10, -27, 0)];
        let last = [route(0, 180, 0), route(-1, 200, 1_000)];
        let visits = [
            Placed {
                costs: &first,
                offset: [0, 0],
            },
            Placed {
                costs: &middle,
                offset: [30, 0],
            },
            Placed {
                costs: &last,
                offset: [0, 0],
            },
        ];
        let mut best = u64::MAX;
        for a in first {
            for b in middle {
                for c in last {
                    let travel =
                        a.exit[0].abs_diff(b.entry[0] + 30) + (b.exit[0] + 30).abs_diff(c.entry[0]);
                    best = best.min(a.internal_nm + b.internal_nm + c.internal_nm + travel * 1000);
                }
            }
        }
        let (decisions, baseline) = select(&visits);
        assert_eq!(baseline, 160_000);
        assert_eq!(decisions.last().unwrap().cumulative_nm, u128::from(best));
        assert_eq!(
            decisions.iter().map(|d| d.candidate).collect::<Vec<_>>(),
            [1, 1, 0]
        );
        assert_eq!(decisions[0].incoming_nm, 0);
        assert_eq!(decisions[1].incoming_nm, 1000);
        assert_eq!(decisions[2].incoming_nm, 0);
        assert_eq!(select(&visits).0, decisions);
    }

    #[test]
    fn empty_single_and_tied_visits_do_not_price_the_origin_or_parking() {
        assert_eq!(select(&[]), (vec![], 0));
        let costs = [route(20, 40, 100), route(0, 0, 100), route(40, 100, 103)];
        let one = Placed {
            costs: &costs,
            offset: [0, 0],
        };
        assert_eq!(select(std::slice::from_ref(&one)).0[0].candidate, 0);
        let same = [route(40, 0, 12); 3];
        let (decisions, baseline) = select(&[
            one,
            Placed {
                costs: &same,
                offset: [0, 0],
            },
        ]);
        assert_eq!(baseline, 112);
        assert!(decisions.iter().all(|d| d.candidate == 0));
    }
}
