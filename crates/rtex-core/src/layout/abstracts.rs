//! An abstract that its class only stores and `\maketitle` prints (`mcmthesis`, `revtex`): the
//! printed paragraphs belong to the abstract's span, and a live compile typesets its body.

use super::{EngineUnit, LayoutStore, SnapshotSpan};
use crate::eligibility::{group_end, skip_env_body, strip_comments};
use rtex_dl::{DisplayList, Item};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Environments inside an abstract that are printed apart from it.
const APART: [&str; 2] = ["keywords", "IEEEkeywords"];

/// Letters a printed paragraph may have that the source lacks (`\today`) before its text goes on.
const GAP: usize = 48;

impl EngineUnit {
    /// What the live engine compiles for the unit's source `text`: the body alone of an abstract
    /// that is printed elsewhere.
    pub fn live_source<'a>(&self, text: &'a str) -> &'a str {
        let body = self.printed_elsewhere.then(|| body_of(text)).flatten();
        body.unwrap_or(text)
    }

    /// Whether an edit from `old` to `new` changes text that is printed apart from the unit.
    pub fn changes_apart(&self, old: &str, new: &str) -> bool {
        let apart = |text| APART.map(|env| env_range(text, env).map(|r| text[r].to_string()));
        self.printed_elsewhere && apart(old) != apart(new)
    }
}

impl LayoutStore {
    /// Gives an abstract without rows the paragraphs of the `\maketitle` below it that print its
    /// text, found by comparing the letters on the page with those of the source.
    pub(super) fn claim_printed_abstracts(&mut self, snapshot: &[SnapshotSpan]) {
        let stored = |u: &EngineUnit| {
            let c = &u.captured;
            c.kind == "env" && c.name.as_deref() == Some("abstract") && c.rows == 0
        };
        for i in 0..self.units.len() {
            let Some(id) = self.units[i].span.filter(|_| stored(&self.units[i])) else {
                continue;
            };
            let mut from = snapshot.iter().skip_while(|s| s.id != id);
            let Some(span) = from.next() else {
                continue;
            };
            let Some(title) = from.find(|s| s.file == span.file) else {
                continue;
            };
            if !strip_comments(&title.text).contains("\\maketitle") {
                continue;
            }
            let Some(body) = body_of(&span.text) else {
                continue;
            };
            let printed: Vec<usize> = (0..self.units.len())
                .filter(|&k| {
                    let c = &self.units[k].captured;
                    let level = i64::from(c.kind == "par");
                    self.units[k].span == Some(title.id)
                        && c.rows > 0
                        && matches!(c.kind.as_str(), "par" | "env")
                        && c.nest == level
                })
                .collect();
            let claimed = self.paragraphs_of(&source_letters(body), &printed);
            // the first one has the context the live engine starts the body in
            let starts = claimed.first().map(|&k| &self.units[k].captured);
            if starts.is_none_or(|c| c.kind != "par") {
                continue;
            }
            self.units[i].span = None;
            for k in claimed {
                let u = &mut self.units[k];
                u.span = Some(id);
                u.printed_elsewhere = true;
                // its source, not the line of the `\maketitle`
                u.captured.begin_line = span.first_line;
                u.captured.end_line = Some(span.last_line);
                u.captured.end_file = None;
            }
        }
    }

    /// Those of the units `printed` that hold `body`, in order: the first begins where it does
    /// (a title or an author above it does not), and none follows once its text is used up
    /// (keywords may repeat its words).
    fn paragraphs_of(&self, body: &str, printed: &[usize]) -> Vec<usize> {
        let mut found = Vec::new();
        let mut rest = body;
        for &k in printed {
            if rest.len() < 4 {
                break;
            }
            match after_paragraph(
                rest,
                &printed_letters(&self.units[k], &self.pages),
                found.is_empty(),
            ) {
                Some(after) => {
                    found.push(k);
                    rest = after;
                }
                None if found.is_empty() => {}
                None => break,
            }
        }
        found
    }
}

/// The body of the environment that is all of `text`.
fn body_of(text: &str) -> Option<&str> {
    let mut text = text.trim();
    while text.starts_with('%') {
        text = text.split_once('\n')?.1.trim_start();
    }
    let (name, inner) = text.strip_prefix("\\begin{")?.split_once('}')?;
    let (body, after) = inner.rsplit_once(&format!("\\end{{{name}}}"))?;
    let after = after.trim();
    (after.is_empty() || after.starts_with('%')).then_some(body.trim())
}

/// Where the first environment `env` of `text` stands.
fn env_range(text: &str, env: &str) -> Option<std::ops::Range<usize>> {
    let begin = format!("\\begin{{{env}}}");
    let start = text.find(&begin)?;
    Some(start..skip_env_body(text, start + begin.len(), env)?)
}

/// The letters and digits of `text`, in lower case and without ligatures (a page has `ﬁ` for
/// `fi`).
fn letters(text: impl Iterator<Item = char>) -> String {
    let mut out = String::new();
    for c in text.filter(|c| c.is_alphanumeric()) {
        match c {
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// The letters an abstract's body prints, without command names and what is printed apart.
fn source_letters(body: &str) -> String {
    let mut text = strip_comments(body);
    for env in APART {
        while let Some(range) = env_range(&text, env) {
            text.replace_range(range, "");
        }
    }
    let mut out = String::new();
    let mut parts = text.split('\\');
    out.extend(parts.next());
    for part in parts {
        let name = part.len()
            - part
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .len();
        let (command, rest) = part.split_at(name);
        // the argument is a name, not text
        let named = ["begin", "end", "label", "ref", "eqref", "keywords"].contains(&command);
        let argument = (named && rest.starts_with('{')).then(|| group_end(rest.as_bytes(), 0));
        out.push_str(&rest[argument.flatten().unwrap_or(0)..]);
    }
    letters(out.chars())
}

/// The letters the page has for `unit`.
fn printed_letters(unit: &EngineUnit, pages: &BTreeMap<i64, Arc<DisplayList>>) -> String {
    let on: BTreeSet<i64> = unit.captured.placements.iter().map(|p| p.page).collect();
    let lines = on.iter().filter_map(|n| pages.get(n));
    let items = lines
        .flat_map(|dl| dl.rows_of(unit.uid))
        .flat_map(|l| &l.items);
    letters(items.filter_map(|item| match item {
        Item::Glyph { char, .. } => char::from_u32(*char as u32),
        _ => None,
    }))
}

/// What is left of the abstract's letters `rest` after a paragraph with the letters `printed`.
/// The paragraph begins where `rest` does (after a `GAP` unless it is the `first`) and ends in
/// it; None when it is no part of the abstract.
fn after_paragraph<'a>(rest: &'a str, printed: &str, first: bool) -> Option<&'a str> {
    let gap = if first { 2 } else { GAP };
    let cut = |n: usize| {
        printed
            .char_indices()
            .nth(n)
            .map_or(printed.len(), |(i, _)| i)
    };
    // a macro may begin within the first twelve letters
    let (head, at) = [cut(12), cut(6)].into_iter().find_map(|head| {
        let at = rest.find(printed.get(..head).filter(|h| !h.is_empty())?)?;
        (at <= gap).then_some((head, at))
    })?;
    let after_head = &rest[at + head..];
    let last = printed.char_indices().rev().nth(11).map_or(0, |(i, _)| i);
    let tail = &printed[last.max(head)..];
    let end = after_head
        .find(tail)
        .filter(|t| *t <= printed.len() * 2 + GAP)
        .map_or(0, |t| t + tail.len());
    Some(&after_head[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_is_read_without_its_commands_and_keywords() {
        let text = "% note\n\\begin{abstract}\n\\label{a}Größe \\emph{we} find\\\\ it. % no\n\
                    \\begin{keywords}\nfind; it\n\\end{keywords}\n\\end{abstract} % end";
        let body = body_of(text).unwrap();
        assert!(body.starts_with("\\label") && body.ends_with("\\end{keywords}"));
        assert_eq!(source_letters(body), "größewefindit");
        assert_eq!(body_of("\\begin{abstract}a\\end{abstract} b"), None);
        assert_eq!(body_of("\\begin{abstract}a"), None);
    }

    #[test]
    fn paragraphs_are_matched_in_order_until_the_text_is_used_up() {
        let body = "citytraffickeepsgrowingweuseageneticalgorithmwithasensitivityanalysis";
        let rest = after_paragraph(body, "citytraffickeepsgrowing", true).unwrap();
        let second = "weuseageneticalgorithmwithasensitivityanalysis";
        assert_eq!(rest, second);
        assert_eq!(after_paragraph(rest, second, false), Some(""));
        // keywords and a title that repeat its words
        let keywords = "keywordsgeneticalgorithmsensitivityanalysis";
        assert_eq!(after_paragraph(rest, keywords, false), None);
        let body = "westudytrafficflowoptimizationinlargecities";
        assert_eq!(after_paragraph(body, "trafficflowoptimization", true), None);
        // the source has nothing for the `\today` in the first paragraph
        let body = "model1usesagraphthesecondparagraph";
        let rest = after_paragraph(body, "model1december302026usesagraph", true).unwrap();
        assert_eq!(after_paragraph(rest, "thesecondparagraph", false), Some(""));
    }
}
