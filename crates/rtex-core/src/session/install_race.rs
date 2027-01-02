//! Tests of what happens while a layout is being installed: the new layout is built without the
//! locks (`pass_deliver`), so edits, live results and engine restarts run between the copy it
//! starts from and the swap. `before_swap` is that point: a test types there. Skipped without
//! lualatex.

use super::state::Shared;
use super::*;
use crate::document::{Edit, ParaId, Revision, Span, SpanKind};
use crate::layout::Fragment;
use rtex_dl::{DisplayList, Line};
use std::collections::{BTreeSet, HashSet};

type Hook = Arc<dyn Fn() + Send + Sync>;
/// By build folder: the tests of this process each have a session.
static HOOKS: Mutex<BTreeMap<PathBuf, Hook>> = Mutex::new(BTreeMap::new());

/// Called by the background thread each time it has classified the units for a layout, before
/// it takes the locks and swaps the layout in.
pub(super) fn before_swap(s: &Shared) {
    let hook = HOOKS.lock().get(&s.cfg.build_dir).cloned();
    if let Some(hook) = hook {
        hook();
    }
}

fn hook(s: &Session, f: impl Fn() + Send + Sync + 'static) {
    HOOKS
        .lock()
        .insert(s.shared.cfg.build_dir.clone(), Arc::new(f));
}

const TEXT: &str = "Several plain words that fill a line or two of the page, enough of them for \
    the paragraph to break into rows, and for a word typed in it to move the ones that follow it \
    on to the next row, as it would in any document that somebody is writing at the moment.";

/// A session on `body`, not running yet: `pause_background(false)` starts its first pass.
fn open(name: &str, body: &str) -> Option<(Arc<Session>, PathBuf)> {
    if let Err(e) = TexLive::discover() {
        eprintln!("SKIP: {e}");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-race-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    let doc = format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n");
    std::fs::write(root.join("project/main.tex"), doc).unwrap();
    let mut cfg = SessionConfig::new(root.join("project"), "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(10);
    cfg.fast_budget = Duration::from_secs(5);
    cfg.start_background_paused = true;
    Some((Arc::new(Session::open(cfg).unwrap()), root))
}

fn close(s: Arc<Session>, root: PathBuf) {
    HOOKS.lock().remove(&s.shared.cfg.build_dir);
    // the background thread may be inside the hook, which holds the session
    let mut s = s;
    loop {
        match Arc::try_unwrap(s) {
            Ok(s) => break s.close(),
            Err(shared) => s = shared,
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = std::fs::remove_dir_all(root);
}

/// Waits for the layout of the text as it is now, once it is stable; returns every event so far.
fn settled(s: &Session) -> Vec<Event> {
    let now = s.versions().source_revision;
    let (last, mut events) = s.wait_for(Duration::from_secs(240), |e| {
        matches!(e, Event::LayoutUpdate { versions, convergence: Convergence::Converged, .. }
            if versions.source_revision >= now)
    });
    events.push(last.expect("a converged layout of the last edit"));
    events
}

fn replace(s: &Session, start: usize, end: usize, text: &str) -> EditResult {
    let edit = Edit {
        start_byte: start,
        end_byte: end,
        text: text.into(),
    };
    s.apply_edit("main.tex", edit).unwrap()
}

/// The edit that types ` word` after the first word of span `id`.
fn typed(s: &Session, id: ParaId) -> Edit {
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let r = &spans.iter().find(|sp| sp.id == id).unwrap().range;
    let at = r.start + doc[r.clone()].find(' ').unwrap();
    Edit {
        start_byte: at,
        end_byte: at,
        text: " word".into(),
    }
}

fn type_in(s: &Session, id: ParaId) -> EditResult {
    s.apply_edit("main.tex", typed(s, id)).unwrap()
}

fn span_with(s: &Session, needle: &str) -> Span {
    let at = s.document_text("main.tex").unwrap().find(needle).unwrap();
    let spans = s.spans("main.tex");
    spans.into_iter().find(|sp| sp.range.contains(&at)).unwrap()
}

/// The writer: picks each edit from the text as it is, so the log replays on another session.
#[derive(Default)]
struct Writer {
    seed: u64,
    log: Vec<Edit>,
    /// The spans of the text at each revision.
    spans_at: BTreeMap<Revision, HashSet<ParaId>>,
    /// Edits made during an install: revision, and the layout that came without its text.
    during: Vec<(Revision, u64)>,
}

impl Writer {
    fn pick(&mut self, n: usize) -> usize {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.seed >> 33) as usize % n
    }

    fn edit(&mut self, s: &Session) -> Revision {
        let doc = s.document_text("main.tex").unwrap();
        let spans = s.spans("main.tex");
        let pars: Vec<&Span> = spans
            .iter()
            .filter(|sp| sp.kind == SpanKind::Body && doc[sp.range.clone()].contains(' '))
            .collect();
        let sp = pars[self.pick(pars.len())];
        let text = &doc[sp.range.clone()];
        let first = sp.range.start + text.find(' ').unwrap();
        let after = sp.range.start + text.trim_end().len();
        let next = spans.iter().find(|n| n.range.start >= sp.range.end);
        let (start, end, new) = match self.pick(12) {
            0 | 1 => (first, first + 1, "\n\n".into()),
            2 | 3 if next.is_some_and(|n| n.kind == SpanKind::Body) => {
                (after, next.unwrap().range.start, " ".into())
            }
            4 => (after, after, "\n\n\\section{Typed}".into()),
            5 if self.log.len() > 12 && !doc.contains("\\zz") => {
                let at = doc.find("\\begin{document}").unwrap();
                (at, at, "\\newcommand\\zz{z}\n".into())
            }
            _ => (first, first, format!(" w{}", self.log.len())),
        };
        let r = replace(s, start, end, &new);
        self.log.push(Edit {
            start_byte: start,
            end_byte: end,
            text: new,
        });
        let ids = s.spans("main.tex").iter().map(|sp| sp.id).collect();
        self.spans_at.insert(r.source_revision, ids);
        r.source_revision
    }
}

/// What a host shows, from the events alone (docs/embedding.md).
#[derive(Default, PartialEq, Debug)]
struct Host {
    pages: BTreeMap<i64, String>,
    /// First row of each unit: page, baseline.
    placed: BTreeMap<ParaId, (i64, i64)>,
    eligible: Vec<ParaId>,
    /// Live results on screen and the revision each shows.
    live: BTreeMap<ParaId, Revision>,
}

fn first_row(f: &[Fragment]) -> Option<(i64, i64)> {
    f.first().map(|f| (f.page, f.baselines[0]))
}

/// The page list with its paragraph and unit numbers counted from the page's first: a layout
/// that only moves them does not report the page, so a host may hold outdated ones.
fn page_json(dl: &DisplayList) -> String {
    let first = |number: fn(&Line) -> i64| dl.lines.iter().map(number).find(|n| *n != 0);
    let (par, unit) = (first(|l| l.par), first(|l| l.unit));
    let mut dl = dl.clone();
    for l in &mut dl.lines {
        l.par -= par.filter(|_| l.par != 0).unwrap_or(0);
        l.unit -= unit.filter(|_| l.unit != 0).unwrap_or(0);
    }
    serde_json::to_string(&dl).unwrap()
}

impl Host {
    fn take(&mut self, e: &Event, w: &Writer) {
        match e {
            Event::ParagraphUpdate {
                par_id,
                versions,
                status,
                fragments,
                ..
            } if status.starts_with("ok") => {
                if let (Some(at), Some(row)) = (self.placed.get(par_id), first_row(fragments)) {
                    assert_eq!(
                        *at, row,
                        "{par_id:?} placed on another layout than the last"
                    );
                }
                self.live.insert(*par_id, versions.source_revision);
            }
            Event::LayoutUpdate {
                versions,
                compile,
                convergence,
                pages_changed,
                pages_total,
                placements,
                eligible_paragraphs,
                ..
            } => {
                assert_eq!(*compile, CompileStatus::Ok);
                // the live results the host keeps; the layout must hold the text of the others
                let keep = match convergence {
                    Convergence::Stale { pending_since } => *pending_since,
                    _ => Revision::MAX,
                };
                self.live.retain(|_, rev| *rev >= keep);
                for (rev, layout) in &w.during {
                    assert!(
                        *layout != versions.layout_version || *rev >= keep,
                        "the edit at {rev} is lost with {versions:?}, {convergence:?}"
                    );
                }
                for p in pages_changed {
                    self.pages.insert(p.page, page_json(&p.dl));
                }
                self.pages.retain(|n, _| n <= pages_total);
                self.placed = placements
                    .iter()
                    .filter_map(|p| Some((p.par_id, first_row(&p.fragments)?)))
                    .collect();
                self.eligible.clone_from(eligible_paragraphs);
                if let Some(ids) = w.spans_at.get(&versions.source_revision) {
                    for id in eligible_paragraphs {
                        assert!(
                            ids.contains(id),
                            "{id:?} is not in the text of {versions:?}"
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

/// Types in every install and between them, splits, joins, headings and a preamble change
/// included, then compares what the host shows with a session where no edit met an install.
#[test]
fn typing_during_installs_ends_where_typing_between_them_does() {
    let body: String = (0..24)
        .map(|n| match n % 6 {
            0 => format!("\\section{{S{n}}}\\label{{s{n}}}\n\nSee~\\ref{{s0}} {TEXT}\n\n"),
            _ => format!("Item {n} {TEXT}\n\n"),
        })
        .collect();
    for seed in [1, 2] {
        let Some((s, root)) = open(&format!("typed-{seed}"), &body) else {
            return;
        };
        let writer = Arc::new(Mutex::new(Writer {
            seed,
            ..Default::default()
        }));
        let swaps = Arc::new(AtomicU64::new(0));
        const SWAPS: u64 = 12;
        {
            let (s2, writer, swaps) = (s.clone(), writer.clone(), swaps.clone());
            hook(&s, move || {
                if swaps.fetch_add(1, Ordering::SeqCst) >= SWAPS {
                    return;
                }
                let next = s2.versions().layout_version + 1;
                let mut w = writer.lock();
                for _ in 0..1 + w.pick(3) {
                    let rev = w.edit(&s2);
                    w.during.push((rev, next));
                }
                // let the live results of the old layout come in
                let ms = [0, 5, 60][w.pick(3)];
                drop(w);
                std::thread::sleep(Duration::from_millis(ms));
            });
        }
        s.pause_background(false);
        let deadline = Instant::now() + Duration::from_secs(400);
        while swaps.load(Ordering::SeqCst) < SWAPS {
            assert!(
                Instant::now() < deadline,
                "{} swaps",
                swaps.load(Ordering::SeqCst)
            );
            let mut w = writer.lock();
            // not before the first layout (the other session types after it), and not in every
            // pass: a layout of the current text is the one an edit during its install can miss
            if swaps.load(Ordering::SeqCst) % 4 > 1 {
                w.edit(&s);
            }
            let ms = 20 + w.pick(200) as u64;
            drop(w);
            std::thread::sleep(Duration::from_millis(ms));
        }
        s.request_layout();
        let mut events = settled(&s);
        // and one layout that keeps the first page
        let mut w = writer.lock();
        let spans = s.spans("main.tex");
        let last = spans.iter().rfind(|sp| sp.kind == SpanKind::Body).unwrap();
        w.log.push(typed(&s, last.id));
        s.apply_edit("main.tex", w.log.last().unwrap().clone())
            .unwrap();
        s.request_layout();
        events.extend(settled(&s));
        let mut host = Host::default();
        for e in &events {
            host.take(e, &w);
        }

        let (calm, calm_root) = open(&format!("calm-{seed}"), &body).unwrap();
        calm.pause_background(false);
        let mut events = settled(&calm);
        calm.pause_background(true);
        for e in &w.log {
            calm.apply_edit("main.tex", e.clone()).unwrap();
        }
        calm.pause_background(false);
        calm.request_layout();
        events.extend(settled(&calm));
        let mut expected = Host::default();
        for e in &events {
            expected.take(e, &Writer::default());
        }
        eprintln!("seed {seed}: {} edits", w.log.len());
        assert_eq!(
            s.document_text("main.tex"),
            calm.document_text("main.tex"),
            "seed {seed}"
        );
        assert!(host.pages.len() > 1 && !host.eligible.is_empty());
        let stored: Vec<i64> = s.shared.layout.lock().pages.keys().copied().collect();
        assert_eq!(stored, Vec::from_iter(host.pages.keys().copied()));
        assert!(host == expected, "seed {seed}: {host:#?}\n{expected:#?}");
        drop(w);
        close(calm, calm_root);
        close(s, root);
    }
}

/// A unit that crashed the engine goes live again once a clean pass is the layout, not while
/// that pass is still being installed: until then its context comes from the text that crashed.
#[test]
fn a_quarantine_holds_until_the_clean_layout_is_in() {
    let body = format!("First {TEXT}\n\nSecond {TEXT}\n\n");
    let Some((s, root)) = open("quarantine", &body) else {
        return;
    };
    s.pause_background(false);
    settled(&s);
    let crashed = span_with(&s, "First");
    let rev = s.versions().source_revision;
    let live = &s.shared.live;
    // the current layout had errors, so the crash gets no retry on it
    live.lock().on_unclean_pass();
    live.lock().quarantine(crashed.id, crashed.hash, rev, false);
    let during = Arc::new(Mutex::new(None));
    {
        let (s2, during) = (s.clone(), during.clone());
        hook(&s, move || {
            during
                .lock()
                .get_or_insert_with(|| type_in(&s2, crashed.id));
        });
    }
    type_in(&s, span_with(&s, "Second").id);
    s.request_layout();
    settled(&s);
    let during = during.lock().take().expect("an edit during the install");
    assert_eq!(during.routed, "background", "{:?}", during.reasons);
    assert!(during.reasons[0].starts_with("EngineFailed"));
    let after = type_in(&s, crashed.id);
    assert_eq!(after.routed, "fast", "{:?}", after.reasons);
    close(s, root);
}

/// A pass or a layout that holds the files must not count an edit still waiting for them: the
/// host would drop its live result for a layout without it.
#[test]
fn a_revision_counts_once_its_text_is_in() {
    let Some((s, root)) = open("revision", &format!("First {TEXT}\n\n")) else {
        return;
    };
    let id = span_with(&s, "First").id;
    let edit = typed(&s, id);
    std::thread::scope(|scope| {
        let files = s.shared.files.lock();
        let before = s.shared.source_revision.load(Ordering::SeqCst);
        let typing = scope.spawn(|| s.apply_edit("main.tex", edit).unwrap());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(s.shared.source_revision.load(Ordering::SeqCst), before);
        drop(files);
        assert_eq!(typing.join().unwrap().source_revision, before + 1);
    });
    close(s, root);
}

/// A live request for span `id` as it is now, under edit id 99.
fn request(s: &Session, id: ParaId) -> FastRequest {
    let files = s.shared.files.lock();
    let layout = s.shared.layout.lock();
    let policy = s.shared.policy.lock();
    let fb = &files["main.tex"];
    let span = fb.span(id).unwrap();
    s.route_span("main.tex", &files, fb, span, 2, 99, &layout, &policy)
        .0
        .unwrap()
}

/// Queues the requests for the engine thread together: it serves the smallest span id first.
fn queue(s: &Session, requests: impl IntoIterator<Item = FastRequest>) {
    let mut pending = s.shared.pending.lock();
    pending.extend(requests.into_iter().map(|r| (r.par_id, r)));
    drop(pending);
    s.shared.pending_signal.0.send(()).ok();
}

/// Two units edited before a swap and compiled after it: the first gets its context, under its
/// new unit id, from the new layout; that id was the second one's in the old layout.
#[test]
fn requests_that_cross_a_swap_keep_their_own_contexts() {
    // the paragraph after a heading is not indented, the next one is
    let body = format!("First {TEXT}\n\n\\section{{A}}\n\nSecond {TEXT}\n\nThird {TEXT}\n\n");
    let Some((s, root)) = open("contexts", &body) else {
        return;
    };
    s.pause_background(false);
    settled(&s);
    s.pause_background(true);
    let uid = |id| s.shared.layout.lock().unit(id).unwrap().uid;
    let (second, third) = (span_with(&s, "Second"), span_with(&s, "Third"));
    let old = uid(third.id);
    let at = s.document_text("main.tex").unwrap().find("First").unwrap();
    replace(&s, at, at, "New.\n\n");
    let requests = [second.id, third.id].map(|id| request(&s, id));
    s.pause_background(false);
    settled(&s);
    assert_eq!(uid(second.id), old);
    // the warm-up of the new layout is done
    std::thread::sleep(Duration::from_millis(500));
    queue(&s, requests);
    let mut seen = BTreeSet::new();
    while seen.len() < 2 {
        let (e, _) = s.wait_for(Duration::from_secs(30), |e| {
            matches!(e, Event::ParagraphUpdate { edit_id: 99, .. })
        });
        let Some(Event::ParagraphUpdate { par_id, dl, .. }) = e else {
            panic!("no result, only {seen:?}");
        };
        let same = s.shared.layout.lock().probe_check(par_id, &dl);
        assert_eq!(same, Ok(()), "{par_id:?}");
        seen.insert(par_id);
    }
    close(s, root);
}

/// Requests whose unit left the layout while they waited: only the one whose text no layout
/// shows is reported as waiting for a pass, and that pass comes (#95).
#[test]
fn a_request_without_a_unit_waits_only_for_a_pass_that_comes() {
    let body = format!("Gone {TEXT}\n\nCovered {TEXT}\n\nMissing {TEXT}\n\nLast {TEXT}\n\n");
    let Some((s, root)) = open("no-unit", &body) else {
        return;
    };
    s.pause_background(false);
    settled(&s);
    let [gone, covered, missing] = ["Gone", "Covered", "Missing"].map(|w| span_with(&s, w));
    let mut requests = [gone.id, covered.id, missing.id].map(|id| request(&s, id));
    replace(&s, gone.range.start, covered.range.start, "");
    settled(&s);
    // the warm-up of the new layout is done
    std::thread::sleep(Duration::from_millis(500));
    {
        let mut layout = s.shared.layout.lock();
        for id in [covered.id, missing.id] {
            layout.by_span.remove(&id);
        }
        let shown = layout.snapshot_revision;
        for (r, rev) in requests.iter_mut().zip([shown + 1, shown, shown + 1]) {
            r.versions.source_revision = rev;
        }
    }
    queue(&s, requests);
    let (e, _) = s.wait_for(Duration::from_secs(30), |e| {
        matches!(e, Event::BackgroundScheduled { .. })
    });
    let Some(Event::BackgroundScheduled { par_id, .. }) = e else {
        panic!("the edit no layout shows was not reported");
    };
    assert_eq!(par_id, Some(missing.id));
    let (layout, _) = s.wait_for(Duration::from_secs(60), |e| {
        matches!(e, Event::LayoutUpdate { .. })
    });
    assert!(layout.is_some(), "no pass followed");
    close(s, root);
}
