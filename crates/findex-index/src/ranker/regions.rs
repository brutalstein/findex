//! Which lines of the ranked files to show under a token budget.
//!
//! A file is cut along its syntax into segments: whole definitions, the heads of long ones and
//! the code between them. A segment has a chance to be needed if its file is; a file has a
//! chance of its own, from its place in the ranking. Every token then goes where it buys the
//! most: into one more file, or into more lines around the best place of a file already open.
//!
//! The weights are fitted offline (`validation/harness/fit_regions.py`) on the development
//! issues of `validation/golden/explore_split.json`, from the signals computed here.

use super::{best_line, line_masks, squashed, Ranking};
use std::cell::OnceCell;
use std::collections::HashSet;

/// Definitions up to this length are one segment; longer ones are cut inside.
const WHOLE: usize = 60;
/// Target length of a piece of a long definition, or of code outside any.
const PIECE: usize = 24;
/// Lines that open a file: enough to tell what the place is.
pub(crate) const OPENING: usize = 3;
/// Source lines a cut may add at the end of the budget; fewer are not worth reading.
const SMALLEST_CUT: usize = 3;
/// Below this chance to be needed a further line is noise, whatever the budget.
const FLOOR: f32 = 0.2;
/// Files whose scores a file is weighed against.
const RIVALS: usize = 12;

pub const REGION_SIGNALS: [&str; 5] =
    ["local", "around", "container", "defines_name", "named_line"];
pub type RegionSignals = [f32; REGION_SIGNALS.len()];
pub const FILE_SIGNALS: [&str; 4] = ["log_place", "share", "first_test", "later_test"];
pub type FileSignals = [f32; FILE_SIGNALS.len()];

include!("region_weights.rs");

fn chance(signals: &[f32], weights: &[f32], bias: f32) -> f32 {
    let sum: f32 = signals.iter().zip(weights).map(|(s, w)| s * w).sum();
    1.0 / (1.0 + (-sum - bias).exp())
}

/// What the ranking says about each file being needed: `scores` and roles in rank order.
pub(crate) fn file_signals(files: &[(f32, bool)]) -> Vec<FileSignals> {
    let best = files.first().map_or(0.0, |(score, _)| *score);
    let near = files.iter().take(RIVALS);
    let total: f32 = near.map(|(score, _)| (score - best).exp()).sum();
    let mut tests = 0;
    files
        .iter()
        .enumerate()
        .map(|(place, (score, test))| {
            tests += usize::from(*test);
            [
                (1.0 + place as f32).ln(),
                (score - best).exp() / total.max(1e-6),
                f32::from(u8::from(*test && tests == 1)),
                f32::from(u8::from(*test && tests > 1)),
            ]
        })
        .collect()
}

/// Chance that a file is needed.
pub(crate) fn file_chance(signals: &FileSignals) -> f32 {
    chance(signals, &FILE_WEIGHTS, FILE_BIAS)
}

#[derive(Debug, Clone)]
pub struct Segment {
    /// 1-based, inclusive.
    pub first: usize,
    pub last: usize,
    pub signals: RegionSignals,
}

impl Segment {
    /// Chance that its lines are needed when its file is.
    fn chance(&self) -> f32 {
        chance(&self.signals, &REGION_WEIGHTS, REGION_BIAS)
    }
}

/// A file that may be shown.
pub(crate) struct Subject {
    pub chance: f32,
    pub segments: Vec<Segment>,
    /// The line to open at, when something better than the signals chose it.
    pub opening: Option<usize>,
    /// Tokens of every line, counted when first asked for: most lines of a file never compete.
    pub costs: Vec<OnceCell<usize>>,
    /// Tokens of the line that names the place.
    pub heading: usize,
    /// Every line as shown, to recognize copies.
    pub lines: Vec<String>,
    /// The line of each segment that covers the task best.
    pub centres: Vec<usize>,
}

/// One region of a file while it grows: segments `low..=high`, lines `first..=last`.
#[derive(Clone, Copy)]
struct Open {
    low: usize,
    high: usize,
    first: usize,
    last: usize,
}

impl Subject {
    fn cost(&self, first: usize, last: usize) -> usize {
        (first..=last).map(|line| self.line_cost(line)).sum()
    }

    fn line_cost(&self, line: usize) -> usize {
        *self.costs[line - 1].get_or_init(|| crate::context::line_cost(&self.lines[line - 1]))
    }

    fn text(&self, first: usize, last: usize) -> String {
        let lines = self.lines[first - 1..last].iter().map(|line| line.trim());
        lines
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The best segment whose text no better file has shown, opened at its best lines.
    fn open(&self, shown: &HashSet<String>) -> Option<Open> {
        let place = if let Some(line) = self.opening {
            let holds = |s: &Segment| (s.first..=s.last).contains(&line);
            self.segments.iter().position(holds)?
        } else {
            let mut order: Vec<usize> = (0..self.segments.len()).collect();
            order.sort_by(|a, b| {
                let chance = |i: &usize| self.segments[*i].chance();
                chance(b).total_cmp(&chance(a)).then(a.cmp(b))
            });
            let new = order.iter().find(|i| {
                let segment = &self.segments[**i];
                !shown.contains(&self.text(segment.first, segment.last))
            });
            *new.or(order.first())?
        };
        let segment = &self.segments[place];
        let centre = self.opening.unwrap_or(self.centres[place]);
        // The first line of a short definition says more than the line after the best one.
        let first = centre.saturating_sub(OPENING / 2).max(segment.first);
        let last = (first + OPENING - 1).min(segment.last);
        let first = (last + 1).saturating_sub(OPENING).max(segment.first);
        Some(Open {
            low: place,
            high: place,
            first,
            last,
        })
    }

    /// The ways a region can grow: to its whole segment first, then by a neighbour.
    fn growths(&self, open: Open) -> Vec<(Open, f32)> {
        let (low, high) = (&self.segments[open.low], &self.segments[open.high]);
        if open.first > low.first || open.last < high.last {
            let whole = Open {
                first: low.first,
                last: high.last,
                ..open
            };
            return vec![(whole, low.chance())];
        }
        let mut found = Vec::new();
        if let Some(next) = self.segments.get(open.high + 1) {
            found.push((
                Open {
                    high: open.high + 1,
                    last: next.last,
                    ..open
                },
                next.chance(),
            ));
        }
        if let Some(previous) = open.low.checked_sub(1).map(|i| &self.segments[i]) {
            found.push((
                Open {
                    low: open.low - 1,
                    first: previous.first,
                    ..open
                },
                previous.chance(),
            ));
        }
        found
    }

    /// As much of a growth as `left` pays for, downwards first.
    fn cut(&self, from: Open, to: Open, left: usize) -> Option<Open> {
        let (mut open, mut left) = (from, left);
        while open.last < to.last && self.line_cost(open.last + 1) <= left {
            left -= self.line_cost(open.last + 1);
            open.last += 1;
        }
        while open.first > to.first && self.line_cost(open.first - 1) <= left {
            left -= self.line_cost(open.first - 1);
            open.first -= 1;
        }
        let added = (open.last - from.last) + (from.first - open.first);
        (added >= SMALLEST_CUT).then_some(open)
    }
}

/// Chooses at most one region per file, in the order of `files`. The first `certain` files are
/// opened in order as long as the budget lasts; the others, and every further line, compete by
/// expected value per token. `discovery` is what opening a needed file is worth, in lines.
pub(crate) fn allocate(
    files: &[Subject],
    budget: usize,
    certain: usize,
    discovery: f32,
) -> Vec<Option<(usize, usize)>> {
    let mut open: Vec<Option<Open>> = vec![None; files.len()];
    let mut shown = HashSet::new();
    let mut left = budget;
    let whole = |file: &Subject, region: Open| {
        let segment = &file.segments[region.low];
        file.text(segment.first, segment.last)
    };
    // What each file would open with, and the text of that segment.
    let mut openings: Vec<Option<(Open, String)>> = files
        .iter()
        .map(|file| file.open(&HashSet::new()).map(|o| (o, whole(file, o))))
        .collect();
    let mut show = |file: usize, openings: &mut [Option<(Open, String)>]| {
        let Some((_, text)) = openings[file].take() else {
            return;
        };
        shown.insert(text.clone());
        for (file, opening) in files.iter().zip(openings) {
            // Only a copy of what was just shown has to open somewhere else.
            if opening.as_ref().is_some_and(|(_, known)| *known == text) {
                *opening = file.open(&shown).map(|o| (o, whole(file, o)));
            }
        }
    };
    let price = |file: usize, region: Open| {
        files[file].heading + files[file].cost(region.first, region.last)
    };
    for file in 0..certain.min(files.len()) {
        let Some((region, _)) = openings[file] else {
            continue;
        };
        if price(file, region) <= left {
            left -= price(file, region);
            open[file] = Some(region);
            show(file, &mut openings);
        }
    }
    loop {
        let mut best: Option<(f32, usize, Open, usize)> = None;
        let mut offer = |value: f32, file: usize, region: Open, cost: usize| {
            if best.is_none_or(|(known, ..)| value > known) {
                best = Some((value, file, region, cost));
            }
        };
        for (index, file) in files.iter().enumerate() {
            let Some(region) = open[index] else {
                let Some((region, _)) = openings[index].as_ref().filter(|_| index >= certain)
                else {
                    continue;
                };
                let region = *region;
                let cost = price(index, region);
                if cost <= left {
                    let lines = (region.last + 1 - region.first) as f32;
                    let worth = discovery + lines * file.segments[region.low].chance();
                    offer(file.chance * worth / cost as f32, index, region, cost);
                }
                continue;
            };
            let growths = file.growths(region).into_iter();
            for (grown, chance) in growths.filter(|(_, chance)| file.chance * chance >= FLOOR) {
                let spent = file.cost(region.first, region.last);
                let mut grown = grown;
                if file.cost(grown.first, grown.last) - spent > left {
                    let Some(part) = file.cut(region, grown, left) else {
                        continue;
                    };
                    grown = Open {
                        low: region.low,
                        high: region.high,
                        ..part
                    };
                }
                let cost = (file.cost(grown.first, grown.last) - spent).max(1);
                let lines = (grown.last - region.last) + (region.first - grown.first);
                offer(
                    file.chance * chance * lines as f32 / cost as f32,
                    index,
                    grown,
                    cost,
                );
            }
        }
        let Some((_, file, region, cost)) = best else {
            break;
        };
        let new = open[file].is_none();
        open[file] = Some(region);
        left = left.saturating_sub(cost);
        if new {
            show(file, &mut openings);
        }
    }
    open.into_iter()
        .map(|region| region.map(|r| (r.first, r.last)))
        .collect()
}

/// A definition of the file: 1-based inclusive lines and its name.
pub struct Span {
    pub first: usize,
    pub last: usize,
    pub name: String,
}

/// Consecutive pieces of `first..=last`, cut at blank lines near the target length.
fn cut(lines: &[&str], first: usize, last: usize, out: &mut Vec<(usize, usize)>) {
    let blank = |line: usize| lines[line - 1].trim().is_empty();
    let mut start = first;
    while start <= last {
        if blank(start) {
            start += 1;
            continue;
        }
        let mut end = (start + PIECE - 1).min(last);
        if end < last {
            // The last blank line of the second half, or the full length.
            if let Some(at) = (start + PIECE / 2..=end).rev().find(|line| blank(*line)) {
                end = at;
            }
        }
        let next = end + 1;
        while end > start && blank(end) {
            end -= 1;
        }
        out.push((start, end));
        start = next;
    }
}

/// Lines a definition brings along: its decorators, attributes and doc comment.
fn with_lead(lines: &[&str], first: usize, floor: usize) -> usize {
    let mut start = first;
    while start > floor {
        let above = lines[start - 2].trim_start();
        let attached = above.starts_with(['#', '@', '*', '['])
            || above.starts_with("//")
            || above.starts_with("/*")
            || above.starts_with("--");
        if !attached || first - start >= 12 {
            break;
        }
        start -= 1;
    }
    start
}

/// Non-overlapping segments in order, covering every line that is not blank.
/// `spans` are sorted by first line, longer ones first.
pub(crate) fn segments(lines: &[&str], spans: &[Span]) -> Vec<(usize, usize)> {
    let total = lines.len();
    let mut out = Vec::new();
    // Definitions still open, innermost last; `at` is the first line not yet covered.
    let mut at = 1;
    for (index, span) in spans.iter().enumerate() {
        let last = span.last.min(total);
        if span.first < at || span.first > last {
            continue;
        }
        let length = last + 1 - span.first;
        let inner = spans[index + 1..]
            .iter()
            .take_while(|s| s.first <= last)
            .any(|s| s.first > span.first && s.last < last);
        if length > WHOLE && inner {
            // Its members are segments of their own; its head goes with the code before them.
            let lead = with_lead(lines, span.first, at);
            if lead > at {
                cut(lines, at, lead - 1, &mut out);
            }
            at = lead;
            continue;
        }
        let lead = with_lead(lines, span.first, at);
        if lead > at {
            cut(lines, at, lead - 1, &mut out);
        }
        if length <= WHOLE {
            out.push((lead, last));
        } else {
            cut(lines, lead, last, &mut out);
        }
        at = last + 1;
    }
    if at <= total {
        cut(lines, at, total, &mut out);
    }
    out
}

impl Ranking {
    /// Every segment of a ranked file with its signals, and the line of each that covers the
    /// task best. `named` lines come from the report itself.
    pub(crate) fn segments(
        &self,
        text: &str,
        spans: &[Span],
        named: &[usize],
    ) -> (Vec<Segment>, Vec<usize>) {
        let query = &self.query;
        let lines: Vec<&str> = text.lines().collect();
        let masks = line_masks(text, query);
        let total: f32 = query.terms.iter().map(|t| t.weight).sum::<f32>().max(1e-6);
        // A word on every other line of this file does not tell its lines apart.
        let rarity: Vec<f32> = query
            .terms
            .iter()
            .enumerate()
            .map(|(term, known)| {
                let count = masks.iter().filter(|mask| *mask & (1 << term) != 0).count();
                let share = (1.0 + lines.len() as f32) / (count as f32 + 0.5);
                known.weight * share.ln().max(0.0)
            })
            .collect();
        let names: HashSet<String> = query.names.iter().map(|name| squashed(name)).collect();
        let answers: Vec<u64> = spans.iter().map(|s| query.mask(&s.name)).collect();
        let is_named = |line: &usize| named.contains(line);
        let mut centres = Vec::new();
        let mut found: Vec<Segment> = segments(&lines, spans)
            .into_iter()
            .map(|(first, last)| {
                let inside = &masks[first - 1..last];
                let local: f32 = rarity
                    .iter()
                    .enumerate()
                    .map(|(term, rarity)| {
                        let count = inside
                            .iter()
                            .filter(|mask| *mask & (1 << term) != 0)
                            .count();
                        rarity * count as f32 / (count as f32 + 1.0)
                    })
                    .sum();
                let length = (last + 1 - first) as f32;
                let mut own = spans.iter().filter(|s| (first..=last).contains(&s.first));
                let defines = own.any(|s| names.contains(&squashed(&s.name)));
                let outer = spans
                    .iter()
                    .zip(&answers)
                    .filter(|(s, _)| s.first < first && s.last >= last)
                    .fold(0, |all, (_, mask)| all | mask);
                let trace = (first..=last).find(is_named);
                let covering = first - 1 + best_line(inside, query);
                centres.push(trace.unwrap_or(covering));
                Segment {
                    first,
                    last,
                    signals: [
                        local / (1.0 + length / 30.0).sqrt(),
                        0.0,
                        query.weight(outer) / total,
                        f32::from(u8::from(defines)),
                        f32::from(u8::from(trace.is_some())),
                    ],
                }
            })
            .collect();
        let best = found.iter().map(|s| s.signals[0]).fold(1e-6, f32::max);
        for segment in &mut found {
            segment.signals[0] /= best;
        }
        // Code next to the answer is usually part of it.
        let local: Vec<f32> = found.iter().map(|s| s.signals[0]).collect();
        for (index, segment) in found.iter_mut().enumerate() {
            let before = index.checked_sub(1).map_or(0.0, |i| local[i]);
            let after = local.get(index + 1).copied().unwrap_or(0.0);
            segment.signals[1] = before.max(after);
        }
        (found, centres)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn span(first: usize, last: usize, name: &str) -> Span {
        let name = name.to_owned();
        Span { first, last, name }
    }

    /// A file of ten-token lines cut into segments, each with its `local` signal.
    fn subject(chance: f32, segments: &[(usize, usize, f32)], text: &str) -> Subject {
        let total = segments.last().map_or(0, |(_, last, _)| *last);
        let segment = |(first, last, local): &(usize, usize, f32)| Segment {
            first: *first,
            last: *last,
            signals: [*local, 0.0, 0.0, 0.0, 0.0],
        };
        Subject {
            chance,
            segments: segments.iter().map(segment).collect(),
            opening: None,
            costs: vec![OnceCell::from(10); total],
            heading: 10,
            lines: (0..total).map(|line| format!("{text} {line}")).collect(),
            centres: segments.iter().map(|(first, ..)| *first).collect(),
        }
    }

    #[test]
    fn segments_cover_every_line_with_code_once_and_keep_short_definitions_whole() {
        let mut source = vec!["use a;", "", "/// Says hello.", "fn hello() {", "}", ""];
        source.extend(["struct Long;", "impl Long {"]);
        source.extend(["    fn member() {", "    }", ""].repeat(30));
        source.extend(["}", "", "fn tail() {}"]);
        let last = source.len();
        let mut spans = vec![
            span(4, 5, "hello"),
            span(7, 7, "Long"),
            span(8, last - 2, "Long"),
        ];
        spans.extend((0..30).map(|i| span(9 + 3 * i, 10 + 3 * i, "member")));
        spans.push(span(last, last, "tail"));
        let found = segments(&source, &spans);
        assert_eq!(
            found[..2],
            [(1, 1), (3, 5)],
            "a doc comment stays with its item"
        );
        assert!(found.contains(&(9, 10)) && found.contains(&(last, last)));
        let mut covered = vec![0; last + 1];
        for (first, last) in found {
            covered[first..=last].iter_mut().for_each(|n| *n += 1);
        }
        for (line, text) in source.iter().enumerate() {
            let expected = usize::from(!text.is_empty());
            assert!(
                covered[line + 1] <= 1 && covered[line + 1] >= expected,
                "{line} {text}"
            );
        }
        assert!(segments(&[], &[span(1, 3, "gone")]).is_empty());
        assert_eq!(segments(&["a"], &[span(1, 9, "beyond")]), [(1, 1)]);
    }

    #[test]
    fn a_sure_file_gets_the_budget_and_unsure_ones_share_it() {
        let file = |chance| subject(chance, &[(1, 20, 1.0), (21, 60, 0.0)], "line");
        let sure = allocate(&[file(0.95), file(0.05), file(0.05)], 300, 0, 10.0);
        assert!(sure[0].is_some_and(|(first, last)| first == 1 && last >= 20));
        assert_eq!(sure[1..], [None, None]);
        let unsure = allocate(&[file(0.3), file(0.3), file(0.3)], 130, 0, 10.0);
        assert!(unsure.iter().all(Option::is_some), "{unsure:?}");
    }

    #[test]
    fn a_budget_is_never_exceeded_and_unlikely_lines_do_not_fill_it() {
        let files: Vec<_> = [0.9, 0.5, 0.2, 0.1]
            .map(|chance| {
                subject(
                    chance,
                    &[(1, 30, 0.2), (31, 44, 1.0), (45, 90, 0.0)],
                    "line",
                )
            })
            .into_iter()
            .collect();
        let price = |(first, last): (usize, usize)| 10 + 10 * (last + 1 - first);
        for certain in [0, files.len()] {
            for budget in [0, 39, 40, 95, 400, 1000, 100_000] {
                let shown = allocate(&files, budget, certain, 10.0);
                let spent: usize = shown.iter().flatten().copied().map(price).sum();
                assert!(spent <= budget, "{spent} > {budget}");
                if budget == 100_000 {
                    assert_eq!(shown[0], Some((1, 90)));
                    assert!(shown[3].is_some_and(|(a, b)| b + 1 - a == OPENING));
                }
            }
        }
    }

    #[test]
    fn a_copy_opens_at_something_not_yet_shown() {
        let file = || subject(0.5, &[(1, 5, 1.0), (6, 10, 0.5)], "same");
        let shown = allocate(&[file(), file()], 80, 2, 0.0);
        assert_eq!(shown, [Some((1, 3)), Some((6, 8))]);
    }

    #[test]
    fn the_first_test_counts_wherever_it_ranks_and_scores_only_count_apart() {
        let signals = file_signals(&[(5.0, false), (4.0, false), (1.0, true), (0.5, true)]);
        let moved = file_signals(&[(9.0, false), (8.0, false), (5.0, true), (4.5, true)]);
        assert_eq!(signals, moved);
        let chances: Vec<f32> = signals.iter().map(file_chance).collect();
        assert!(
            chances[0] > chances[1] && chances[2] > chances[3],
            "{chances:?}"
        );
        assert!(file_signals(&[]).is_empty());
    }
}
