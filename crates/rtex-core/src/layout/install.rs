//! Installing a finished pass as the current layout: units and their contexts, the mapping from units to source spans, and the page lists (a page whose bytes are unchanged keeps its decoded list).

use super::read_files::ReadFiles;
use super::{EngineUnit, LayoutStore, SnapshotSpan};
use crate::capture::{CaptureResult, CapturedParagraph, CapturedUnit};
use crate::document::{find_inputs, strip_comment, ParaId, Revision};
use crate::eligibility::UnitShape;
use rtex_dl::DisplayList;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// The key of a file the capture names.
pub(super) fn project_file(name: &str) -> String {
    let file = crate::paths::key(name);
    file.trim_start_matches("./").to_string()
}

/// The capture reports physical input lines. When source spans share a line, use the
/// captured unit's kind and name to require a unique match.
fn source_span(u: &CapturedUnit, file: &str, snapshot: &[SnapshotSpan]) -> Option<ParaId> {
    let mut containing = snapshot
        .iter()
        .filter(|s| s.file == file && (s.first_line..=s.last_line).contains(&u.begin_line))
        .peekable();
    if let Some(first) = containing.next() {
        if containing.peek().is_none() {
            return Some(first.id);
        }
        let mut matching = std::iter::once(first).chain(containing).filter(|s| {
            match (&s.shape, u.kind.as_str()) {
                (Some(UnitShape::Par), "par") => true,
                (Some(UnitShape::Env(name)), "env")
                | (Some(UnitShape::Heading(name)), "heading") => u.name.as_ref() == Some(name),
                _ => false,
            }
        });
        let span = matching.next()?;
        return matching.next().is_none().then_some(span.id);
    }
    // A unit can begin in the gap between two spans. A paragraph belongs to the next span
    // when it reaches it (seen after \newpage in standby passes). Otherwise a macro on the
    // previous span's last line may have read ahead (hyperref's \maketitle wrapper).
    if u.kind == "par" {
        if let Some(next) = snapshot.iter().find(|s| {
            s.file == file
                && s.first_line > u.begin_line
                && u.end_line.unwrap_or(u.begin_line) >= s.first_line
        }) {
            return Some(next.id);
        }
    }
    snapshot
        .iter()
        .find(|s| s.file == file && s.last_line + 1 == u.begin_line)
        .map(|s| s.id)
}

/// Whether the last paragraph of `file` goes on with the text of `to`, the span it ended in,
/// which has the `\input` of `file` or is in the file read next.
fn goes_on_in(file: &str, to: &SnapshotSpan) -> bool {
    if matches!(to.shape, Some(UnitShape::Heading(_))) {
        return false;
    }
    let inputs = find_inputs(&to.text);
    let this = |t: &str| t == file || file.strip_suffix(".tex") == Some(t);
    let input = inputs.iter().rfind(|(_, t, _)| this(t));
    let rest = to.text[input.map_or(0, |(i, ..)| i.end)..]
        .lines()
        .map(|l| strip_comment(l).trim())
        .find(|l| !l.is_empty());
    rest.is_some_and(|rest| {
        let command = rest.strip_prefix('\\').unwrap_or_default();
        let name = command.split(|c: char| !c.is_ascii_alphabetic()).next();
        // these end it; \clearpage and the like are often on the next line
        !matches!(
            name,
            Some("par" | "end" | "newpage" | "clearpage" | "cleardoublepage" | "appendix")
                | Some("bibliography" | "printbibliography")
        )
    })
}

impl LayoutStore {
    /// An empty store that goes on from this one: `install` reads the next pass into it (pages
    /// that did not change keep their lists) while this one stays in use.
    pub fn successor(&self) -> LayoutStore {
        LayoutStore {
            layout_version: self.layout_version,
            context_revision: self.context_revision,
            pages: self.pages.clone(),
            page_hashes: self.page_hashes.clone(),
            ..Default::default()
        }
    }

    /// Install a finished capture pass and index its unambiguous source span mappings.
    pub fn install(
        &mut self,
        cap: &CaptureResult,
        snapshot: Vec<SnapshotSpan>,
        snapshot_revision: Revision,
    ) -> anyhow::Result<Vec<i64>> {
        self.layout_version += 1;
        self.context_revision += 1;
        self.snapshot_revision = snapshot_revision;
        self.units.clear();
        self.by_span.clear();
        let changed = self.install_pages(cap)?;
        self.units_from_capture(cap, &snapshot);
        self.claim_printed_abstracts(&snapshot);
        self.merge_composite_units();
        self.group_open_around(&snapshot);
        self.split_spans = self.find_split_spans(&snapshot);
        self.snapshot_index = snapshot
            .iter()
            .enumerate()
            .map(|(i, sp)| (sp.id, i))
            .collect();
        self.snapshot_spans = snapshot;
        self.capture_dir = Some(cap.out_dir.clone());
        self.pdf = Some(cap.pdf.clone());
        let labels =
            crate::background::read_aux_labels(&cap.out_dir.join(format!("{}.aux", cap.jobname)));
        self.labels_hash = crate::document::hash_str(&format!("{labels:?}"));
        self.labels = Arc::new(labels);
        Ok(changed)
    }

    /// Drops the mappings of the spans in `ids`: their units keep their rows but map to no span,
    /// and the spans leave the snapshot. A restored layout installs the saved spans whose text
    /// changed under placeholder ids (so their units do not fall back onto a neighbour's span),
    /// then removes them with this.
    pub fn unmap_spans(&mut self, ids: &std::collections::HashSet<ParaId>) {
        if ids.is_empty() {
            return;
        }
        for u in self.units.iter_mut() {
            if u.span.is_some_and(|id| ids.contains(&id)) {
                u.span = None;
            }
        }
        self.by_span.retain(|id, _| !ids.contains(id));
        self.snapshot_spans.retain(|sp| !ids.contains(&sp.id));
        self.snapshot_index = self
            .snapshot_spans
            .iter()
            .enumerate()
            .map(|(i, sp)| (sp.id, i))
            .collect();
    }

    /// One engine unit per captured unit.
    fn units_from_capture(&mut self, cap: &CaptureResult, snapshot: &[SnapshotSpan]) {
        let paras: HashMap<i64, &CapturedParagraph> =
            cap.json.paragraphs.iter().map(|p| (p.seq, p)).collect();
        let read_files = ReadFiles::of(snapshot);
        for u in &cap.json.units {
            let file = project_file(u.file.as_deref().unwrap_or("./main.tex"));
            let span = source_span(u, &file, snapshot).or_else(|| read_files.reader(&file));
            let mut flags: BTreeMap<String, i64> = BTreeMap::new();
            let mut members = Vec::new();
            for seq in &u.seqs {
                if let Some(p) = paras.get(seq) {
                    for (k, v) in &p.flags {
                        *flags.entry(k.clone()).or_default() += v;
                    }
                    members.push((p.groupcode.clone(), p.nest));
                }
            }
            // the unit's body paragraph: the first member at the unit's own nesting level with a
            // para/begin record (footnote text and \parbox contents are line-broken earlier, at
            // deeper levels)
            let first_para = u
                .seqs
                .iter()
                .filter_map(|s| paras.get(s))
                .find(|p| p.nest == 1 && p.begin.is_some())
                .or_else(|| {
                    u.seqs
                        .iter()
                        .filter_map(|s| paras.get(s))
                        .find(|p| p.begin.is_some())
                })
                .or_else(|| u.seqs.first().and_then(|s| paras.get(s)))
                .map(|p| (*p).clone());
            let body = first_para.as_ref().filter(|_| u.kind == "par");
            let mut others = u.seqs.iter().filter_map(|s| paras.get(s));
            if others
                .any(|p| p.nest == 1 && p.line_widths() > 1 && body.map(|b| b.seq) != Some(p.seq))
            {
                flags.insert("parshape".into(), 1);
            }
            self.units.push(EngineUnit {
                uid: u.uid,
                captured: u.clone(),
                first_para,
                flags,
                members,
                span,
                uids: vec![u.uid],
                printed_elsewhere: false,
            });
        }
    }

    /// Joins the paragraph units of one span into a composite unit, then indexes the spans that
    /// have exactly one unit.
    fn merge_composite_units(&mut self) {
        // Several consecutive paragraph units in one span (an explicit \par, a title line followed
        // by a text line) form one composite unit: the fast path typesets the span as one box, and
        // its rows are the members' rows in order. The first member provides the context.
        // A breakable box (tcolorbox) split over pages draws each part in a picture begun in
        // vertical mode, which the capture records as a unit of its own: those join too.
        let joinable = |u: &CapturedUnit| {
            (u.kind == "par" && u.nest == 1)
                || (u.kind == "env"
                    && matches!(
                        u.name.as_deref(),
                        Some("tikzpicture" | "circuitikz" | "pgfpicture")
                    ))
        };
        let mut idx_by_span: HashMap<ParaId, Vec<usize>> = HashMap::new();
        for (i, eu) in self.units.iter().enumerate() {
            if let Some(id) = eu.span {
                idx_by_span.entry(id).or_default().push(i);
            }
        }
        let mut merged_away: Vec<usize> = Vec::new();
        for idxs in idx_by_span.values() {
            let mut idxs = idxs.clone();
            idxs.sort();
            // a run-in heading's unit ends with the list its text runs into; text that follows
            // the list on the same line is in the heading's span. A table of contents has its
            // heading above entries read from another file
            let units: Vec<&EngineUnit> = idxs.iter().map(|&i| &self.units[i]).collect();
            let (first, rest) = units.split_first().unwrap();
            let heads = |u: &CapturedUnit| {
                u.runin || (u.kind == "heading" && rest.iter().all(|r| r.captured.file != u.file))
            };
            let joins = |u: &EngineUnit| u.printed_elsewhere || joinable(&u.captured);
            let first_joins = joins(first) || heads(&first.captured);
            if rest.is_empty() || !first_joins || !rest.iter().all(|u| joins(u)) {
                continue;
            }
            let (first, rest) = idxs.split_first().unwrap();
            let mut placements = Vec::new();
            let mut seqs = Vec::new();
            let mut members = Vec::new();
            let mut flags: BTreeMap<String, i64> = BTreeMap::new();
            let mut end_line = None;
            let mut end_file = None;
            let mut group = None;
            let mut uids = Vec::new();
            let mut advanced: BTreeMap<String, i64> = BTreeMap::new();
            for i in rest {
                let u = &self.units[*i];
                if let Some(a) = &u.captured.advanced {
                    advanced.extend(a.iter().map(|(k, v)| (k.clone(), *v)));
                }
                placements.extend(u.captured.placements.iter().cloned());
                seqs.extend(u.captured.seqs.iter().cloned());
                members.extend(u.members.iter().cloned());
                // (wrapfig begins the paragraph after its figure twice; its first line has the
                // figure, which a live compile would not set)
                if u.first_para.as_ref().is_some_and(|p| p.line_widths() > 1) {
                    flags.insert("parshape".into(), 1);
                }
                for (k, v) in &u.flags {
                    *flags.entry(k.clone()).or_default() += v;
                }
                end_line = u.captured.end_line.or(end_line);
                end_file = u.captured.end_file.clone();
                group = u.captured.group.clone();
                uids.push(u.uid);
                merged_away.push(*i);
            }
            let f = &mut self.units[*first];
            f.captured.end_file = end_file;
            f.captured.group = group;
            f.captured.placements.extend(placements);
            for (k, p) in f.captured.placements.iter_mut().enumerate() {
                p.row = k as i64 + 1;
            }
            f.captured.rows = f.captured.placements.len() as i64;
            f.captured.seqs.extend(seqs);
            f.members.extend(members);
            for (k, v) in flags {
                *f.flags.entry(k).or_default() += v;
            }
            if end_line.is_some() {
                f.captured.end_line = end_line;
            }
            if !advanced.is_empty() {
                let mut all = f.captured.advanced.take().unwrap_or_default();
                all.extend(advanced);
                f.captured.advanced = Some(all);
            }
            f.uids.extend(uids);
        }
        for i in merged_away {
            self.units[i].span = None;
        }
        let mut per_span_count: HashMap<ParaId, usize> = HashMap::new();
        for id in self.units.iter().filter_map(|u| u.span) {
            *per_span_count.entry(id).or_default() += 1;
        }
        for (i, eu) in self.units.iter_mut().enumerate() {
            if let Some(id) = eu.span {
                if per_span_count[&id] == 1 {
                    self.by_span.insert(id, i);
                } else {
                    eu.span = None; // ambiguous: several units for one span
                }
            }
        }
    }

    /// Gives a paragraph inside a group that began before its span (`\begingroup\small` above
    /// several paragraphs) that group's font and color instead of the ones outside. A blank line
    /// ends a span, so a group still open at the one that ended the paragraph is not the span's
    /// own; `{\Large Title\par}` ends its paragraph within the span.
    fn group_open_around(&mut self, snapshot: &[SnapshotSpan]) {
        for span in snapshot {
            let Some(&i) = self.by_span.get(&span.id) else {
                continue;
            };
            let u = &mut self.units[i];
            if u.captured.end_file.is_none() && u.captured.end_line <= Some(span.last_line) {
                continue;
            }
            let Some(g) = u.captured.group.take() else {
                continue;
            };
            if let Some(b) = u.first_para.as_mut().and_then(|p| p.begin.as_mut()) {
                b.nfss = g.nfss.clone();
                b.color = g.color.clone();
            }
            u.captured.nfss = g.nfss;
            u.captured.color = g.color;
        }
    }

    /// The spans that share one captured unit: its lines go past its span into one that has no
    /// unit of its own. The source is cut at a float's `\end`, but the paragraph the float began
    /// in goes on after it when no blank line follows. A heading ends the paragraph before it.
    fn find_split_spans(&self, snapshot: &[SnapshotSpan]) -> HashSet<ParaId> {
        let mut split = HashSet::new();
        for (i, from) in snapshot.iter().enumerate() {
            let Some(unit) = self.unit(from.id).map(|u| &u.captured) else {
                continue;
            };
            let Some(end) = unit.end_line else {
                continue;
            };
            if let Some(file) = unit.end_file.as_deref().map(project_file) {
                let mut ended_in = snapshot.iter().filter(|to| {
                    to.file == file && (to.first_line..=to.last_line + 1).contains(&end)
                });
                if ended_in.any(|to| goes_on_in(&from.file, to)) {
                    split.insert(from.id);
                }
                continue;
            }
            for to in snapshot[i + 1..].iter().take_while(|to| {
                to.file == from.file && to.first_line <= end && self.unit(to.id).is_none()
            }) {
                let ends_paragraph = matches!(to.shape, None | Some(UnitShape::Heading(_)));
                if to.first_line > from.last_line && !ends_paragraph {
                    split.extend([from.id, to.id]);
                }
            }
        }
        split
    }

    /// Reads the pass's page lists and returns the pages a host has to draw again.
    fn install_pages(&mut self, cap: &CaptureResult) -> anyhow::Result<Vec<i64>> {
        // a page whose capture bytes are unchanged keeps its decoded list (after an edit most
        // pages are): read and hash every page, decode only the others
        let mut fresh = Vec::new();
        for n in 1..=cap.json.pages {
            let bytes = cap.page_bytes(n)?;
            let h = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                bytes.hash(&mut h);
                h.finish()
            };
            let dl = if self.page_hashes.get(&n) == Some(&h) && self.pages.contains_key(&n) {
                None
            } else {
                Some(Arc::new(DisplayList::from_binary(&bytes)?))
            };
            fresh.push((n, h, dl));
        }
        let mut old_pages = std::mem::take(&mut self.pages);
        let mut changed = Vec::new();
        let mut new_hashes = BTreeMap::new();
        for (n, h, dl) in fresh {
            let dl = match dl {
                Some(dl) => {
                    // (a degraded page's list does not tell all that is on it)
                    let same =
                        |old: &Arc<DisplayList>| dl.is_exact() && dl.same_but_renumbered(old);
                    if !old_pages.get(&n).is_some_and(same) {
                        changed.push(n);
                    }
                    dl
                }
                None => old_pages.remove(&n).expect("checked above"),
            };
            new_hashes.insert(n, h);
            self.pages.insert(n, dl);
        }
        for old in self.page_hashes.keys() {
            if !new_hashes.contains_key(old) {
                changed.push(*old);
            }
        }
        self.page_hashes = new_hashes;
        Ok(changed)
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;

    #[test]
    fn same_line_spans_require_a_unique_shape_match() {
        let span = |id, shape| SnapshotSpan {
            id: ParaId(id),
            file: "main.tex".into(),
            first_line: 10,
            last_line: 10,
            last_revision: 1,
            background_only: false,
            shape: Some(shape),
            text: String::new(),
        };
        let mut snapshot = vec![
            span(1, UnitShape::Par),
            span(2, UnitShape::Heading("section".into())),
            span(3, UnitShape::Heading("subsection".into())),
        ];
        let unit = |kind: &str, name: Option<&str>| CapturedUnit {
            kind: kind.into(),
            name: name.map(str::to_owned),
            begin_line: 10,
            end_line: Some(10),
            ..Default::default()
        };
        let par = unit("par", None);
        let section = unit("heading", Some("section"));
        let subsection = unit("heading", Some("subsection"));
        assert_eq!(source_span(&par, "main.tex", &snapshot), Some(ParaId(1)));
        assert_eq!(
            source_span(&section, "main.tex", &snapshot),
            Some(ParaId(2))
        );
        assert_eq!(
            source_span(&subsection, "main.tex", &snapshot),
            Some(ParaId(3))
        );

        snapshot.push(span(4, UnitShape::Heading("section".into())));
        assert_eq!(source_span(&section, "main.tex", &snapshot), None);
        assert_eq!(source_span(&par, "main.tex", &snapshot), Some(ParaId(1)));
    }

    /// A restored layout passes spans whose text changed under placeholder ids and drops their
    /// mappings after install: the unit of a changed paragraph right after an unchanged heading
    /// must not be attached to the heading.
    #[test]
    fn a_unit_on_a_placeholder_span_is_not_merged_into_its_neighbour() {
        let span = |id, first, last, shape| SnapshotSpan {
            id: ParaId(id),
            file: "main.tex".into(),
            first_line: first,
            last_line: last,
            last_revision: 0,
            background_only: false,
            shape: Some(shape),
            text: String::new(),
        };
        let heading = span(1, 10, 10, UnitShape::Heading("section".into()));
        let changed = span(u64::MAX - 5, 11, 12, UnitShape::Par);
        let unit = |uid, kind: &str, name: Option<&str>, begin, end| CapturedUnit {
            uid,
            kind: kind.into(),
            name: name.map(str::to_owned),
            begin_line: begin,
            end_line: Some(end),
            ..Default::default()
        };
        let dir = std::env::temp_dir().join(format!("rtex-install-ph-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cap = CaptureResult {
            out_dir: dir.clone(),
            jobname: "main".into(),
            json: crate::capture::CaptureJson {
                units: vec![
                    unit(1, "heading", Some("section"), 10, 10),
                    unit(2, "par", None, 11, 12),
                ],
                ..Default::default()
            },
            pdf: dir.join("main.pdf"),
            log: dir.join("main.log"),
            wall: std::time::Duration::ZERO,
            exit_ok: true,
        };
        // left out, the paragraph's unit falls back to the span ending on the line before: two
        // units on the heading's span make it ambiguous, and the heading loses its mapping
        let mut without = LayoutStore::default();
        without.install(&cap, vec![heading.clone()], 0).unwrap();
        assert_eq!(without.by_span.get(&ParaId(1)), None);

        let mut s = LayoutStore::default();
        s.install(&cap, vec![heading, changed], 0).unwrap();
        s.unmap_spans(&std::collections::HashSet::from([ParaId(u64::MAX - 5)]));
        assert_eq!(s.by_span.len(), 1);
        let h = &s.units[s.by_span[&ParaId(1)]];
        assert_eq!(h.uids, vec![1]);
        assert_eq!(s.units.iter().find(|u| u.uid == 2).unwrap().span, None);
        assert_eq!(s.snapshot_spans.len(), 1);
        assert_eq!(s.snapshot_index.get(&ParaId(u64::MAX - 5)), None);
        assert_eq!(s.snapshot_index[&ParaId(1)], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_box_split_over_pages_keeps_its_span() {
        // a breakable tcolorbox: an empty paragraph unit, then one picture unit per part (plugin
        // #51: the span had several units, so no placement, and the cursor could not find it)
        let unit = |uid, kind: &str, name: Option<&str>, nest, page: Option<i64>| CapturedUnit {
            uid,
            kind: kind.into(),
            name: name.map(str::to_owned),
            file: Some("./main.tex".into()),
            begin_line: 12,
            end_line: Some(12),
            nest,
            placements: page
                .map(|page| {
                    vec![crate::capture::Placement {
                        page,
                        row: 1,
                        ..Default::default()
                    }]
                })
                .unwrap_or_default(),
            ..Default::default()
        };
        let units = vec![
            unit(1, "par", None, 1, None),
            unit(2, "env", Some("tikzpicture"), 0, Some(1)),
            unit(3, "env", Some("tikzpicture"), 0, Some(2)),
        ];
        let cap = CaptureResult {
            out_dir: std::env::temp_dir(),
            jobname: "rtex-install-split-box".into(),
            json: crate::capture::CaptureJson {
                units,
                ..Default::default()
            },
            pdf: "main.pdf".into(),
            log: "main.log".into(),
            wall: std::time::Duration::ZERO,
            exit_ok: true,
        };
        let span = SnapshotSpan {
            id: ParaId(7),
            file: "main.tex".into(),
            first_line: 3,
            last_line: 12,
            last_revision: 1,
            background_only: false,
            shape: Some(UnitShape::Env("snote".into())),
            text: String::new(),
        };
        let mut s = LayoutStore::default();
        s.install(&cap, vec![span], 1).unwrap();
        let pages: Vec<i64> = s.units[s.by_span[&ParaId(7)]]
            .captured
            .placements
            .iter()
            .map(|p| p.page)
            .collect();
        assert_eq!(pages, vec![1, 2]);
    }

    #[test]
    fn unchanged_pages_keep_their_list() {
        let dir = std::env::temp_dir().join(format!("rtex-install-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = |n: i64, h: i64| {
            let json = format!(r#"{{"kind":"page","page":{n},"page_height":{h},"lines":[]}}"#);
            let dl = DisplayList::from_json(&json).unwrap();
            std::fs::write(dir.join(format!("main.rtex-page{n}.bin")), dl.to_binary()).unwrap();
        };
        let cap = |pages: i64| CaptureResult {
            out_dir: dir.clone(),
            jobname: "main".into(),
            json: crate::capture::CaptureJson {
                pages,
                ..Default::default()
            },
            pdf: dir.join("main.pdf"),
            log: dir.join("main.log"),
            wall: std::time::Duration::ZERO,
            exit_ok: true,
        };
        let mut s = LayoutStore::default();
        page(1, 100);
        page(2, 200);
        assert_eq!(s.install(&cap(2), vec![], 1).unwrap(), vec![1, 2]);
        // page 1 is unchanged and keeps its list (the marker shows it was not parsed again)
        Arc::make_mut(s.pages.get_mut(&1).unwrap()).depth = 7;
        page(2, 250);
        assert_eq!(s.install(&cap(2), vec![], 2).unwrap(), vec![2]);
        assert_eq!(s.pages[&1].depth, 7);
        assert_eq!(s.page_height(2), Some(250));
        // a page that went away is reported changed
        assert_eq!(s.install(&cap(1), vec![], 3).unwrap(), vec![2]);
        assert_eq!(s.pages.len(), 1);
        // a page whose units were only renumbered has the new numbers but is not reported,
        // unless its list does not tell all that is on it
        let numbered = |unit: i64, flags: &str| {
            let line = format!(r#"{{"unit":{unit},"x":0,"y":0,"w":9,"h":1,"d":0}}"#);
            let json = format!(r#"{{"kind":"page","page":1,"lines":[{line}],"flags":{flags}}}"#);
            let dl = DisplayList::from_json(&json).unwrap();
            std::fs::write(dir.join("main.rtex-page1.bin"), dl.to_binary()).unwrap();
        };
        numbered(3, "{}");
        assert_eq!(s.install(&cap(1), vec![], 4).unwrap(), vec![1]);
        numbered(4, "{}");
        assert_eq!(s.install(&cap(1), vec![], 5).unwrap(), Vec::<i64>::new());
        assert_eq!(s.pages[&1].lines[0].unit, 4);
        numbered(4, r#"{"literal":1}"#);
        s.install(&cap(1), vec![], 6).unwrap();
        numbered(5, r#"{"literal":1}"#);
        assert_eq!(s.install(&cap(1), vec![], 7).unwrap(), vec![1]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
