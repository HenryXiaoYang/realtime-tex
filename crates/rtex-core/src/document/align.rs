//! Matching two versions of a file's spans by content.

use super::Span;

/// Past this many cells (`old` × `new` spans left after the common prefix and suffix) the middle
/// is left unmatched instead of building the table: about 3 MiB of direction bits plus a row.
const MAX_CELLS: usize = 25_000_000;

/// For each span of `old`, the index of the span of `new` with the same kind and content, or
/// `None`: a longest common subsequence over `(kind, hash)`, so the pairs keep their order in both
/// sequences and each span is used once. Where several matchings are equally long, the earliest
/// span of `new` wins.
///
/// A session that restores the previous session's layout matches the units it saved to the
/// spans the files have now: a unit keeps its saved state only where its text is unchanged
/// (see `docs/how-it-works.md`).
pub fn align_spans(old: &[Span], new: &[Span]) -> Vec<Option<usize>> {
    let key = |s: &Span| (s.kind, s.hash);
    let mut out = vec![None; old.len()];
    let mut pre = 0;
    while pre < old.len() && pre < new.len() && key(&old[pre]) == key(&new[pre]) {
        out[pre] = Some(pre);
        pre += 1;
    }
    let mut suf = 0;
    while suf < old.len() - pre
        && suf < new.len() - pre
        && key(&old[old.len() - 1 - suf]) == key(&new[new.len() - 1 - suf])
    {
        out[old.len() - 1 - suf] = Some(new.len() - 1 - suf);
        suf += 1;
    }
    let (a, b) = (&old[pre..old.len() - suf], &new[pre..new.len() - suf]);
    if a.is_empty() || b.is_empty() || a.len().saturating_mul(b.len()) > MAX_CELLS {
        return out;
    }
    // One rolling row of suffix lengths. At a mismatch the forward walk
    // only needs one bit: skip old (including ties), or skip new.
    let width = b.len();
    let mut skip_old = vec![0u64; (a.len() * width).div_ceil(64)];
    let mut row = vec![0u32; width + 1];
    for i in (0..a.len()).rev() {
        let mut diagonal = 0;
        for j in (0..width).rev() {
            let below = row[j];
            if key(&a[i]) == key(&b[j]) {
                row[j] = diagonal + 1;
            } else if below >= row[j + 1] {
                let bit = i * width + j;
                skip_old[bit / 64] |= 1u64 << (bit % 64);
            } else {
                row[j] = row[j + 1];
            }
            diagonal = below;
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let bit = i * width + j;
        if key(&a[i]) == key(&b[j]) {
            out[pre + i] = Some(pre + j);
            i += 1;
            j += 1;
        } else if skip_old[bit / 64] & (1u64 << (bit % 64)) != 0 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{FileBuf, IdAllocator, SpanKind};

    fn doc(paras: &[&str]) -> FileBuf {
        let body: String = paras.iter().map(|p| format!("{p}\n\n")).collect();
        let text =
            format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n");
        FileBuf::new(&text, &mut IdAllocator(0), 1)
    }

    /// For each body paragraph of `old`, the text of the paragraph of `new` it is matched to.
    fn matched(old: &[&str], new: &[&str]) -> Vec<(String, Option<String>)> {
        let (a, b) = (doc(old), doc(new));
        let m = align_spans(&a.spans, &b.spans);
        assert_eq!(m.len(), a.spans.len());
        a.spans
            .iter()
            .zip(&m)
            .filter(|(s, _)| s.kind == SpanKind::Body)
            .map(|(s, j)| {
                let text = |f: &FileBuf, sp: &Span| f.text[sp.range.clone()].trim().to_string();
                (text(&a, s), j.map(|j| text(&b, &b.spans[j])))
            })
            .collect()
    }

    fn pair(a: &str, b: Option<&str>) -> (String, Option<String>) {
        (a.to_string(), b.map(|b| b.to_string()))
    }

    #[test]
    fn packed_directions_match_the_full_table_over_word_boundaries() {
        let a = doc(&["A", "B", "C", "A", "D", "C", "D", "A", "B", "C", "E"]);
        let b = doc(&["F", "A", "C", "B", "D", "A", "C", "A", "D", "B", "F"]);
        let (a, b) = (&a.spans, &b.spans);
        let same = |i: usize, j: usize| a[i].kind == b[j].kind && a[i].hash == b[j].hash;
        let mut table = vec![vec![0; b.len() + 1]; a.len() + 1];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                table[i][j] = if same(i, j) {
                    1 + table[i + 1][j + 1]
                } else {
                    table[i + 1][j].max(table[i][j + 1])
                };
            }
        }
        let mapping = align_spans(a, b);
        let pairs: Vec<_> = mapping
            .into_iter()
            .enumerate()
            .filter_map(|(i, j)| j.map(|j| (i, j)))
            .collect();
        assert!(a.len() * b.len() > 64);
        assert_eq!(pairs.len(), table[0][0]);
        assert!(pairs.iter().all(|&(i, j)| same(i, j)));
        assert!(pairs.windows(2).all(|pair| pair[0].1 < pair[1].1));
    }

    #[test]
    fn identical_texts_match_one_to_one() {
        let a = doc(&["A", "B", "C"]);
        let m = align_spans(&a.spans, &a.spans);
        assert_eq!(m, (0..a.spans.len()).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn an_inserted_paragraph_shifts_the_rest() {
        assert_eq!(
            matched(&["A", "B", "C"], &["A", "X", "B", "C"]),
            vec![
                pair("A", Some("A")),
                pair("B", Some("B")),
                pair("C", Some("C"))
            ]
        );
    }

    #[test]
    fn a_deleted_paragraph_is_unmatched() {
        assert_eq!(
            matched(&["A", "B", "C"], &["A", "C"]),
            vec![pair("A", Some("A")), pair("B", None), pair("C", Some("C"))]
        );
    }

    #[test]
    fn a_changed_paragraph_is_unmatched() {
        assert_eq!(
            matched(&["A", "B", "C"], &["A", "B2", "C"]),
            vec![pair("A", Some("A")), pair("B", None), pair("C", Some("C"))]
        );
    }

    #[test]
    fn duplicates_match_in_order() {
        assert_eq!(
            matched(&["A", "B", "A", "C"], &["A", "C"]),
            vec![
                pair("A", Some("A")),
                pair("B", None),
                pair("A", None),
                pair("C", Some("C"))
            ]
        );
    }

    #[test]
    fn a_moved_paragraph_matches_once() {
        let m = matched(&["A", "B", "C"], &["B", "A", "C"]);
        let ab = m[..2].iter().filter(|(_, j)| j.is_some()).count();
        assert_eq!(ab, 1, "{m:?}");
        assert_eq!(m[2], pair("C", Some("C")));
    }

    #[test]
    fn spans_of_another_kind_never_match() {
        let a = doc(&["A"]);
        let mut b = a.clone();
        for s in b.spans.iter_mut() {
            if s.kind == SpanKind::Body {
                s.kind = SpanKind::Env;
            }
        }
        let m = align_spans(&a.spans, &b.spans);
        for (s, j) in a.spans.iter().zip(&m) {
            assert_eq!(j.is_some(), s.kind != SpanKind::Body);
        }
    }
}
