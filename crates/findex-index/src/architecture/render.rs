//! An architecture as text for an agent: the most useful lines that fit the budget, in reading order.

use super::{Architecture, Component, Dependency, Statement};
use crate::estimated_tokens;

struct Line {
    /// Reading order: section, group and place in the group.
    at: (usize, usize, usize),
    /// Smaller is chosen first.
    rank: usize,
    text: String,
}

const TITLES: [&str; 7] = [
    "",
    "\n## Likely definitions\n",
    "\n## Parts\n",
    "\n## How parts use each other\n",
    "\n## Worth knowing\n",
    "\n## Packages that are not parts of their own\n",
    "\n## Decisions on record\n",
];

fn cite(said: &Statement) -> String {
    format!("{} [{}:{}]", said.text, said.path, said.line)
}

fn list<T>(all: &[T], most: usize, show: impl Fn(&T) -> String) -> String {
    let mut out = all
        .iter()
        .take(most)
        .map(show)
        .collect::<Vec<_>>()
        .join(", ");
    if all.len() > most {
        out.push_str(&format!(" and {} more", all.len() - most));
    }
    out
}

fn s(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

fn show(names: &[String]) -> String {
    if names.is_empty() {
        String::new()
    } else {
        format!(" ({})", names.join(", "))
    }
}

fn arrow(dependency: &Dependency) -> String {
    let proof = dependency
        .evidence
        .iter()
        .take(2)
        .map(|e| format!("{}:{} -> {}{}", e.path, e.line, e.to, show(&e.names)));
    let types = if dependency.types_only {
        ", for types only"
    } else {
        ""
    };
    format!(
        "- `{}` -> `{}`: {} file{}{types}; {}",
        dependency.from,
        dependency.to,
        dependency.files,
        s(dependency.files),
        proof.collect::<Vec<_>>().join("; ")
    )
}

/// Lines on one part. `detail` lowers the rank of what only a closer look needs.
fn part(
    found: &Architecture,
    one: &Component,
    group: usize,
    step: usize,
    close: bool,
    lines: &mut Vec<Line>,
) {
    let mut add = |place: usize, rank: usize, text: String| {
        lines.push(Line {
            at: (2, group, place),
            rank,
            text,
        })
    };
    let mut head = format!("- `{}`", one.id);
    if one.name != one.id && one.package.as_ref() == Some(&one.name) {
        head.push_str(&format!(" (package {})", one.name));
    }
    head.push_str(&format!(": {} file{}", one.files, s(one.files)));
    if one.tests > 0 {
        head.push_str(&format!(", {} tests", one.tests));
    }
    if let Some(said) = &one.declared {
        head.push_str(&format!(". {}", cite(said)));
    }
    add(0, 10 + step, head);
    if !one.entries.is_empty() {
        add(
            1,
            22 + 2 * step,
            format!(
                "  - starts in: {}",
                list(&one.entries, 4, |e| format!("`{e}`"))
            ),
        );
    }
    if !one.offers.is_empty() {
        let offers = list(&one.offers, if close { 10 } else { 4 }, |o| {
            let line = o.line.map_or(String::new(), |l| format!(":{l}"));
            format!(
                "{} ({}{line}, {} user{})",
                o.name,
                o.path,
                o.users,
                s(o.users)
            )
        });
        add(2, 24 + 2 * step, format!("  - others import: {offers}"));
    }
    let near = |out: bool| -> Vec<&Dependency> {
        found
            .dependencies
            .iter()
            .filter(|d| {
                if out {
                    d.from == one.id
                } else {
                    d.to == one.id
                }
            })
            .collect()
    };
    let most = if close { 12 } else { 5 };
    let uses = near(true);
    if !uses.is_empty() {
        add(
            3,
            18 + 2 * step,
            format!(
                "  - uses: {}",
                list(&uses, most, |d| format!("`{}` {}", d.to, d.files))
            ),
        );
    }
    let used = near(false);
    if !used.is_empty() {
        add(
            4,
            20 + 2 * step,
            format!(
                "  - used by: {}",
                list(&used, most, |d| format!("`{}` {}", d.from, d.files))
            ),
        );
    }
    if !one.external.is_empty() {
        add(
            5,
            if close { 34 } else { 60 } + 2 * step,
            format!("  - packages from elsewhere: {}", one.external.join(", ")),
        );
    }
    for (index, room) in one.inside.iter().enumerate() {
        let said = room
            .declared
            .as_ref()
            .map_or(String::new(), |d| format!(". {}", cite(d)));
        let size = if room.files > 1 {
            format!(": {} files", room.files)
        } else {
            String::new()
        };
        add(
            6 + index,
            if close { 26 } else { 66 } + 2 * step + index,
            format!("  - in it: `{}`{size}{said}", room.path),
        );
    }
    if one.unresolved > 0 || one.unread > 0 {
        let mut gaps = Vec::new();
        if one.unresolved > 0 {
            gaps.push(format!(
                "{} imports lead to no indexed file",
                one.unresolved
            ));
        }
        if one.unread > 0 {
            gaps.push(format!(
                "imports of {} files in other languages are not read",
                one.unread
            ));
        }
        add(
            90,
            40 + 2 * step,
            format!("  - not known: {}", gaps.join("; ")),
        );
    }
}

pub(super) fn render(found: &Architecture, budget: usize) -> String {
    let mut lines = Vec::new();
    let whole = found.about.is_empty();
    let head = format!(
        "# Architecture: {} source files, {} tests, {} parts, {} declared packages; snapshot {}",
        found.source_files,
        found.test_files,
        found.components.len(),
        found.packages.len(),
        found.snapshot
    );
    lines.push(Line {
        at: (0, 0, 0),
        rank: 0,
        text: head,
    });
    lines.push(Line { at: (0, 0, 1), rank: 1, text: "Parts are inferred (folders, cut where imports cross least). `a` -> `b` means files of a import files of b; that shows neither run-time calls nor data flow. Quoted purposes are the project's own words and may be out of date.".to_owned() });
    if !whole && !found.named {
        lines.push(Line {
            at: (0, 0, 2),
            rank: 2,
            text: "These parts are guessed from the words of the question.".to_owned(),
        });
    }
    if found.source_files == 0 {
        lines.push(Line {
            at: (0, 0, 3),
            rank: 2,
            text: "No source files in a known language are indexed here.".to_owned(),
        });
    }
    if !found.likely_files.is_empty() {
        let files = list(&found.likely_files, 8, |f| format!("`{f}`"));
        lines.push(Line {
            at: (0, 0, 4),
            rank: if found.named { 29 } else { 8 },
            text: format!("Files that fit the question best: {files}"),
        });
    }
    for (index, one) in found.matches.iter().enumerate() {
        let part = one
            .component
            .as_ref()
            .map_or(String::new(), |c| format!(" in `{c}`"));
        lines.push(Line {
            at: (1, index, 0),
            rank: if found.named { 30 } else { 9 } + index * 2,
            text: format!("- {}:{} {}{part}", one.path, one.line, one.name),
        });
    }
    if whole {
        // Large parts and those that others lean on come first.
        let weight = |c: &Component| {
            let ends: usize = found
                .dependencies
                .iter()
                .filter(|d| d.from == c.id || d.to == c.id)
                .map(|d| d.files)
                .sum();
            c.files + ends
        };
        let mut order: Vec<&Component> = found.components.iter().collect();
        order.sort_by_key(|c| std::cmp::Reverse(weight(c)));
        for (index, one) in order.into_iter().enumerate() {
            part(found, one, index, index, false, &mut lines);
        }
    } else {
        for (index, id) in found.about.iter().enumerate() {
            if let Some(one) = found.components.iter().find(|c| &c.id == id) {
                part(
                    found,
                    one,
                    index,
                    index * 5,
                    found.named || index == 0,
                    &mut lines,
                );
            }
        }
    }
    for (index, dependency) in found.dependencies.iter().enumerate() {
        lines.push(Line {
            at: (3, index, 0),
            rank: if found.named { 21 } else { 28 } + index * 2,
            text: arrow(dependency),
        });
    }
    for (index, cycle) in found
        .cycles
        .iter()
        .enumerate()
        .filter(|(_, c)| whole || c.iter().any(|id| found.about.contains(id)))
    {
        let text = format!(
            "- These need each other in a circle: {}",
            list(cycle, 8, |id| format!("`{id}`"))
        );
        lines.push(Line {
            at: (4, 0, index),
            rank: 26 + 6 * index,
            text,
        });
    }
    if whole {
        let mut shared: Vec<(usize, &String)> = found
            .components
            .iter()
            .map(|c| {
                (
                    found.dependencies.iter().filter(|d| d.to == c.id).count(),
                    &c.id,
                )
            })
            .filter(|(n, _)| *n >= 3)
            .collect();
        shared.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        if !shared.is_empty() {
            let text = format!(
                "- Used by several parts: {}",
                list(&shared, 6, |(n, id)| format!("`{id}` ({n} parts)"))
            );
            lines.push(Line {
                at: (4, 1, 0),
                rank: 17,
                text,
            });
        }
        let alone: Vec<&super::Package> = found
            .packages
            .iter()
            .filter(|p| !p.dir.is_empty() && !found.components.iter().any(|c| c.dir == p.dir))
            .collect();
        for (index, chunk) in alone.chunks(6).enumerate() {
            let text = format!(
                "- {}",
                chunk
                    .iter()
                    .map(|p| format!("{} (`{}`)", p.name, p.dir))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            lines.push(Line {
                at: (5, index, 0),
                rank: 56 + 8 * index,
                text,
            });
        }
        for (index, decision) in found.decisions.iter().enumerate() {
            lines.push(Line {
                at: (6, index, 0),
                rank: 36 + 4 * index,
                text: format!("- {}", cite(decision)),
            });
        }
    }
    if found.unassigned > 0 || found.stale_files_left_out > 0 {
        let text = format!("- {} source files are in no part; {} files changed since they were indexed and are not cited", found.unassigned, found.stale_files_left_out);
        lines.push(Line {
            at: (4, 2, 0),
            rank: 8,
            text,
        });
    }
    fit(lines, budget)
}

/// Takes lines by rank while they fit; a line that does not fit is passed over for shorter ones.
fn fit(mut lines: Vec<Line>, budget: usize) -> String {
    lines.sort_by_key(|l| (l.rank, l.at));
    let total = lines.len();
    // What says how much is missing needs room too.
    let room = budget.saturating_sub(24);
    let (mut used, mut titled, mut heads) =
        (0, [false; TITLES.len()], std::collections::BTreeSet::new());
    let mut taken: Vec<Line> = Vec::new();
    for line in lines {
        let (section, group, place) = line.at;
        // A detail without the line it belongs to would hang in the air.
        if section == 2 && place > 0 && !heads.contains(&group) {
            continue;
        }
        let title = if titled[section] {
            0
        } else {
            estimated_tokens(TITLES[section])
        };
        let cost = estimated_tokens(&line.text) + 1 + title;
        if used + cost > room {
            continue;
        }
        used += cost;
        titled[section] = true;
        if section == 2 && place == 0 {
            heads.insert(group);
        }
        taken.push(line);
    }
    loop {
        let out = write(&mut taken, total);
        if estimated_tokens(&out) <= budget || taken.len() <= 1 {
            return out;
        }
        // The estimate of the whole is a little more than that of its lines.
        if let Some(last) = (0..taken.len()).max_by_key(|i| (taken[*i].rank, taken[*i].at)) {
            taken.remove(last);
        }
    }
}

fn write(taken: &mut [Line], total: usize) -> String {
    taken.sort_by_key(|l| l.at);
    let (mut out, mut section) = (String::new(), 0);
    for line in taken.iter() {
        if line.at.0 != section {
            section = line.at.0;
            out.push_str(TITLES[section]);
        }
        out.push_str(&line.text);
        out.push('\n');
    }
    if taken.len() < total {
        out.push_str(&format!(
            "\nTRUNCATED: {} more lines; raise the budget or ask about one part.\n",
            total - taken.len()
        ));
    }
    out
}

impl Architecture {
    /// The answer as JSON of at most `budget` tokens: first the evidence is thinned out, then the smallest parts go.
    #[must_use]
    pub fn json(&self, budget: usize) -> String {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        value["truncated"] = serde_json::Value::Bool(false);
        for round in 0..24 {
            let text = value.to_string();
            if estimated_tokens(&text) <= budget {
                return text;
            }
            value["truncated"] = serde_json::Value::Bool(true);
            let halve = |list: &mut serde_json::Value, least: usize| {
                if let Some(all) = list.as_array_mut() {
                    all.truncate((all.len() / 2).max(least));
                }
            };
            for one in value["dependencies"].as_array_mut().into_iter().flatten() {
                halve(&mut one["evidence"], 1);
            }
            for one in value["components"].as_array_mut().into_iter().flatten() {
                for key in ["inside", "external", "offers"] {
                    halve(&mut one[key], 0);
                }
            }
            for key in ["packages", "decisions", "matches", "likely_files", "cycles"] {
                halve(&mut value[key], 0);
            }
            if round > 1 {
                halve(&mut value["dependencies"], 0);
            }
            if round > 2 {
                let about: Vec<serde_json::Value> =
                    value["about"].as_array().cloned().unwrap_or_default();
                if let Some(all) = value["components"].as_array_mut() {
                    let keep = all.len() / 2;
                    let mut at = 0;
                    all.retain(|c| {
                        at += 1;
                        at <= keep || about.contains(&c["id"]) && round < 8
                    });
                }
            }
        }
        value.to_string()
    }
}
