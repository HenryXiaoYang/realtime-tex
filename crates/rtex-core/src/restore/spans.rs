//! The spans a restored layout is installed with: the saved texts' spans, under today's ids
//! where the text is unchanged and placeholder ids where it is not.

use crate::document::{align_spans, FileBuf, IdAllocator, ParaId};
use crate::eligibility::Policy;
use crate::layout::{snapshot_spans_of, SnapshotSpan};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Ids from here up are never allocated by a session (`IdAllocator` counts from 0): a saved
/// span whose text changed is installed under one so its unit maps to nothing.
pub const PLACEHOLDER_BASE: u64 = u64::MAX - (1 << 32);

/// What `restored_spans` hands to `LayoutStore::install` and the staleness record.
#[derive(Debug, Clone, Default)]
pub struct RestoredSpans {
    /// Every saved span, with the saved lines and text: today's id where the text is unchanged,
    /// a placeholder id where it is not.
    pub spans: Vec<SnapshotSpan>,
    /// The placeholder ids among `spans`, for `LayoutStore::unmap_spans`.
    pub placeholders: HashSet<ParaId>,
    /// Per file with a current span the saved layout does not cover (changed, added, or after a
    /// removed one): the earliest line a live result after it must be flagged from, in the
    /// current text (route.rs flags spans that start after it).
    pub changed: Vec<(String, i64)>,
    /// Files whose text differs from the saved one, or that only one side has.
    pub changed_files: BTreeSet<String>,
}

/// Aligns each saved text (segmented with the session's rules) with the file the session holds
/// now (`document::align_spans`).
pub fn restored_spans(
    saved: &BTreeMap<String, String>,
    files: &BTreeMap<String, FileBuf>,
    policy: &Policy,
    inputted: &BTreeSet<String>,
) -> RestoredSpans {
    let rules = policy.segment_rules();
    let mut placeholder_ids = IdAllocator(PLACEHOLDER_BASE);
    let mut out = RestoredSpans::default();
    for (path, text) in saved {
        let old = FileBuf::with_rules(text, &mut placeholder_ids, 0, rules.clone());
        let mut spans = snapshot_spans_of(&old, path, policy, inputted.contains(path));
        let Some(cur) = files.get(path) else {
            out.changed_files.insert(path.clone());
            for sp in &mut spans {
                sp.last_revision = 0;
                out.placeholders.insert(sp.id);
            }
            out.spans.extend(spans);
            continue;
        };
        if cur.text != *text {
            out.changed_files.insert(path.clone());
        }
        let m = align_spans(&old.spans, &cur.spans);
        let first_line = |j: usize| cur.line_range(&cur.spans[j]).0;
        let mut earliest: Option<i64> = None;
        let mut flag = |line: i64| earliest = Some(earliest.map_or(line, |e: i64| e.min(line)));
        let matched: HashSet<usize> = m.iter().flatten().copied().collect();
        for j in (0..cur.spans.len()).filter(|j| !matched.contains(j)) {
            flag(first_line(j));
        }
        for (i, sp) in spans.iter_mut().enumerate() {
            sp.last_revision = 0;
            match m[i] {
                Some(j) => sp.id = cur.spans[j].id,
                None => {
                    out.placeholders.insert(sp.id);
                    // a removed span: the next unchanged one moved, so flag from just before it
                    if let Some(j) = m[i + 1..].iter().flatten().next() {
                        flag(first_line(*j) - 1);
                    }
                }
            }
        }
        if let Some(line) = earliest {
            out.changed.push((path.clone(), line));
        }
        out.spans.extend(spans);
    }
    for path in files.keys().filter(|k| !saved.contains_key(*k)) {
        out.changed_files.insert(path.clone());
        out.changed.push((path.clone(), 0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRE: &str = "\\documentclass{article}\n\\begin{document}\n";

    fn text(paras: &[&str]) -> String {
        let body: String = paras.iter().map(|p| format!("{p}\n\n")).collect();
        format!("{PRE}{body}\\end{{document}}\n")
    }

    fn policy() -> Policy {
        Policy::from_preamble("\\documentclass{article}\n", &[], &[])
    }

    fn files(texts: &[(&str, String)]) -> BTreeMap<String, FileBuf> {
        let mut ids = IdAllocator(0);
        texts
            .iter()
            .map(|(k, t)| {
                (
                    k.to_string(),
                    FileBuf::with_rules(t, &mut ids, 1, policy().segment_rules()),
                )
            })
            .collect()
    }

    fn saved(texts: &[(&str, String)]) -> BTreeMap<String, String> {
        texts
            .iter()
            .map(|(k, t)| (k.to_string(), t.clone()))
            .collect()
    }

    fn restore(
        saved_texts: &[(&str, String)],
        now: &[(&str, String)],
    ) -> (RestoredSpans, BTreeMap<String, FileBuf>) {
        let f = files(now);
        (
            restored_spans(&saved(saved_texts), &f, &policy(), &BTreeSet::new()),
            f,
        )
    }

    #[test]
    fn unchanged_texts_keep_every_unit() {
        let t = [(
            "main.tex",
            text(&["Alpha one.", "Beta two.", "Gamma three."]),
        )];
        let (r, f) = restore(&t, &t);
        assert!(r.placeholders.is_empty());
        assert!(r.changed.is_empty());
        assert!(r.changed_files.is_empty());
        let ids: Vec<ParaId> = f["main.tex"].spans.iter().map(|s| s.id).collect();
        assert_eq!(r.spans.iter().map(|s| s.id).collect::<Vec<_>>(), ids);
        assert!(r.spans.iter().all(|s| s.last_revision == 0));
    }

    #[test]
    fn a_changed_paragraph_is_a_placeholder_and_a_change() {
        let before = [(
            "main.tex",
            text(&["Alpha one.", "Beta two.", "Gamma three."]),
        )];
        let after = [(
            "main.tex",
            text(&["Alpha one.", "Beta changed.", "Gamma three."]),
        )];
        let (r, f) = restore(&before, &after);
        let fb = &f["main.tex"];
        let beta = fb
            .spans
            .iter()
            .find(|s| fb.text[s.range.clone()].contains("Beta"))
            .unwrap();
        let alpha = fb
            .spans
            .iter()
            .find(|s| fb.text[s.range.clone()].contains("Alpha"))
            .unwrap();
        let gamma = fb
            .spans
            .iter()
            .find(|s| fb.text[s.range.clone()].contains("Gamma"))
            .unwrap();
        assert_eq!(
            r.changed,
            vec![("main.tex".to_string(), fb.line_range(beta).0)]
        );
        assert_eq!(r.changed_files, BTreeSet::from(["main.tex".to_string()]));
        let saved_beta = r
            .spans
            .iter()
            .find(|s| s.text.contains("Beta two"))
            .unwrap();
        assert!(r.placeholders.contains(&saved_beta.id));
        assert!(saved_beta.id.0 >= PLACEHOLDER_BASE);
        let ids: Vec<ParaId> = r.spans.iter().map(|s| s.id).collect();
        assert!(ids.contains(&alpha.id) && ids.contains(&gamma.id));
        let saved_gamma = r.spans.iter().find(|s| s.id == gamma.id).unwrap();
        assert!(saved_gamma.text.contains("Gamma three"));
    }

    #[test]
    fn a_deleted_paragraph_flags_the_one_after_it() {
        let before = [(
            "main.tex",
            text(&["Alpha one.", "Beta two.", "Gamma three."]),
        )];
        let after = [("main.tex", text(&["Alpha one.", "Gamma three."]))];
        let (r, f) = restore(&before, &after);
        let fb = &f["main.tex"];
        let gamma = fb
            .spans
            .iter()
            .find(|s| fb.text[s.range.clone()].contains("Gamma"))
            .unwrap();
        let (file, line) = r.changed[0].clone();
        assert_eq!(file, "main.tex");
        // route.rs flags a span when a change's line is before its first line
        assert!(line < fb.line_range(gamma).0);
        assert_eq!(r.placeholders.len(), 1);
    }

    #[test]
    fn a_new_file_is_a_change() {
        let main = ("main.tex", text(&["Alpha one."]));
        let (r, f) = restore(
            std::slice::from_ref(&main),
            &[main.clone(), ("chap.tex", "New chapter.\n".to_string())],
        );
        assert_eq!(r.changed_files, BTreeSet::from(["chap.tex".to_string()]));
        assert!(r.changed.iter().any(|(k, _)| k == "chap.tex"));
        assert!(r.placeholders.is_empty());
        assert!(!r.spans.iter().any(|s| s.file == "chap.tex"));
        assert!(f.contains_key("chap.tex"));
    }

    #[test]
    fn a_removed_file_gives_placeholders_only() {
        let main = ("main.tex", text(&["Alpha one."]));
        let (r, _) = restore(
            &[main.clone(), ("chap.tex", "Old chapter.\n".to_string())],
            &[main],
        );
        assert_eq!(r.changed_files, BTreeSet::from(["chap.tex".to_string()]));
        let chap: Vec<&SnapshotSpan> = r.spans.iter().filter(|s| s.file == "chap.tex").collect();
        assert!(!chap.is_empty());
        assert!(chap.iter().all(|s| r.placeholders.contains(&s.id)));
    }
}
