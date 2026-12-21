//! Restoring the last layout on reopen: what a session saves, what a later session on the same
//! build folder installs before its first pass, and when it refuses. Skipped without lualatex.

use rtex_core::restore::{current_dir, sha256_hex, Manifest};
use rtex_core::session::CompileStatus;
use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEFS: &str = "\\newcommand{\\thing}{widget}\n";

fn filler(n: usize, topic: &str) -> String {
    (0..n)
        .map(|i| format!("Sentence {i} about the {topic}, which goes on for a while so that the paragraph fills a few lines of the page. "))
        .collect()
}

fn main_tex() -> String {
    format!(
        "\\documentclass{{article}}\n\\input{{defs}}\n\\begin{{document}}\n\\section{{One}}\n{}\n\n{}\n\\begin{{equation}}\\label{{eq:a}}\na = b + c\n\\end{{equation}}\nas equation \\ref{{eq:a}} shows.\n\n\\input{{chap}}\n\nA citation \\cite{{k}} of the \\thing.\n\n{}\n\n\\begin{{thebibliography}}{{9}}\n\\bibitem{{k}} A. Author. \\emph{{A Title}}. 2020.\n\\end{{thebibliography}}\n\\end{{document}}\n",
        filler(12, "first section"),
        filler(10, "equation"),
        filler(30, "closing"),
    )
}

fn chap_tex() -> String {
    format!(
        "\\subsection{{Two}}\n{}\n\n{}\n",
        filler(20, "chapter opening"),
        filler(20, "chapter middle"),
    )
}

/// A fresh project under a fresh root; the build folder is `<root>/build`.
fn project(name: &str) -> Option<(PathBuf, PathBuf)> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-restore-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.tex"), main_tex()).unwrap();
    std::fs::write(project.join("chap.tex"), chap_tex()).unwrap();
    std::fs::write(project.join("defs.tex"), DEFS).unwrap();
    Some((root, project))
}

fn open_at(project: &Path, build: &Path, f: impl FnOnce(&mut SessionConfig)) -> Session {
    let mut cfg = SessionConfig::new(project, "main.tex");
    cfg.build_dir = build.to_path_buf();
    cfg.debounce = Duration::from_millis(50);
    // Exercise layout correctness even on a busy runner. Keep the live compile
    // timeout and the slow-paragraph cutoff below the 120 s event wait.
    cfg.compile_timeout = Duration::from_secs(30);
    cfg.fast_budget = cfg.compile_timeout;
    f(&mut cfg);
    Session::open(cfg).unwrap()
}

/// `Session::wait_for`, requeueing what it skipped.
fn wait(s: &Session, secs: u64, pred: impl FnMut(&Event) -> bool) -> Option<Event> {
    let (ev, others) = s.wait_for(Duration::from_secs(secs), pred);
    for o in others {
        s.requeue(o);
    }
    ev
}

const RESTORED: &str = "restored from the previous session";

fn is_restored(e: &Event) -> bool {
    matches!(e, Event::LayoutUpdate { convergence: Convergence::Converging { reasons, .. }, .. }
        if reasons.iter().any(|r| r == "restored from the previous session"))
}

fn is_provisional(e: &Event) -> bool {
    matches!(e, Event::LayoutUpdate { convergence: Convergence::Converging { reasons, .. }, .. }
        if reasons.iter().any(|r| r == "another pass is running"))
}

/// The next layout that ends a pass run (not provisional, not restored).
fn wait_layout(s: &Session) -> Event {
    wait(s, 240, |e| {
        matches!(e, Event::LayoutUpdate { .. }) && !is_provisional(e) && !is_restored(e)
    })
    .unwrap_or_else(|| panic!("no layout; convergence {:?}", s.convergence()))
}

/// The layout run's end once it has converged (or stopped trying).
fn final_layout(s: &Session) -> Event {
    loop {
        let e = wait_layout(s);
        if !matches!(
            e,
            Event::LayoutUpdate {
                convergence: Convergence::Stale { .. },
                ..
            }
        ) {
            return e;
        }
    }
}

/// The manifest of the current save once `ok` accepts it (a save lands just after its layout).
fn saved(build: &Path, ok: impl Fn(&Manifest) -> bool) -> (PathBuf, Manifest) {
    let restore = build.join("bg/restore");
    let t0 = Instant::now();
    loop {
        if let Some(dir) = current_dir(&restore) {
            if let Ok(b) = std::fs::read(dir.join("manifest.json")) {
                if let Ok(m) = serde_json::from_slice::<Manifest>(&b) {
                    if ok(&m) {
                        return (dir, m);
                    }
                }
            }
        }
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "no save in {}",
            restore.display()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Inserts `text` after the first occurrence of `after` in `file`; the event that answers it
/// (`ParagraphUpdate` or `BackgroundScheduled`).
fn edit(s: &Session, file: &str, after: &str, text: &str) -> Event {
    let doc = s.document_text(file).unwrap();
    let pos = doc
        .find(after)
        .unwrap_or_else(|| panic!("{after:?} not in {file}"))
        + after.len();
    let r = s
        .apply_edit(
            file,
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: text.into(),
            },
        )
        .unwrap();
    let id = r.edit_id;
    wait(s, 120, |e| match e {
        Event::ParagraphUpdate { edit_id, .. } | Event::BackgroundScheduled { edit_id, .. } => {
            *edit_id == id
        }
        _ => false,
    })
    .expect("no answer to the edit")
}

#[test]
fn every_layout_with_pages_is_saved() {
    let Some((root, project)) = project("saved") else {
        return;
    };
    let build = root.join("build");
    let s = open_at(&project, &build, |_| {});
    let Event::LayoutUpdate {
        versions,
        pages_total,
        compile,
        pdf_fallback,
        ..
    } = final_layout(&s)
    else {
        unreachable!()
    };
    assert_eq!(compile, CompileStatus::Ok);
    let (dir, m) = saved(&build, |m| {
        !m.layout.provisional && m.layout.pages == pages_total
    });
    let disk = |f: &str| sha256_hex(&std::fs::read_to_string(project.join(f)).unwrap());
    assert_eq!(
        m.files.keys().map(|k| k.as_str()).collect::<Vec<_>>(),
        vec!["chap.tex", "defs.tex", "main.tex"]
    );
    for f in ["chap.tex", "defs.tex", "main.tex"] {
        assert_eq!(m.files[f], disk(f), "{f}");
        assert!(dir.join("src").join(f).is_file());
    }
    let layout_pdf = pdf_fallback
        .unwrap_or_else(|| build.join(format!("bg/layout-{}.pdf", versions.layout_version)));
    let size = |p: &Path| std::fs::metadata(p).unwrap().len();
    assert_eq!(size(&dir.join("main.pdf")), size(&layout_pdf));
    assert!(dir.join("main.aux").is_file());
}

#[test]
fn a_document_with_errors_is_saved() {
    let Some((root, project)) = project("errors") else {
        return;
    };
    let chap = chap_tex().replace(
        "\\subsection{Two}\n",
        "\\subsection{Two}\n\\undefinedmacro ",
    );
    std::fs::write(project.join("chap.tex"), chap).unwrap();
    let build = root.join("build");
    let s = open_at(&project, &build, |_| {});
    let Event::LayoutUpdate { compile, .. } = final_layout(&s) else {
        unreachable!()
    };
    assert!(
        matches!(compile, CompileStatus::CompiledWithErrors { .. }),
        "{compile:?}"
    );
    saved(&build, |m| !m.layout.provisional);
}

#[test]
fn a_failed_pass_keeps_the_previous_save() {
    let Some((root, project)) = project("failed") else {
        return;
    };
    let build = root.join("build");
    let s = open_at(&project, &build, |_| {});
    final_layout(&s);
    let (before, _) = saved(&build, |m| !m.layout.provisional);
    let broken = main_tex().replace(
        "\\documentclass{article}",
        "\\documentclass{rtexnosuchclass}",
    );
    s.set_document("main.tex", &broken).unwrap();
    s.request_layout();
    let failed = wait(&s, 240, |e| {
        matches!(
            e,
            Event::LayoutUpdate {
                compile: CompileStatus::Failed,
                ..
            }
        )
    });
    assert!(failed.is_some(), "the broken document did not fail");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(current_dir(&build.join("bg/restore")), Some(before));
}

#[test]
fn a_failed_save_does_not_stop_the_session() {
    let Some((root, project)) = project("unsaved") else {
        return;
    };
    let build = root.join("build");
    std::fs::create_dir_all(build.join("bg")).unwrap();
    std::fs::write(build.join("bg/restore"), "not a folder").unwrap();
    let s = open_at(&project, &build, |_| {});
    let Event::LayoutUpdate { compile, .. } = final_layout(&s) else {
        unreachable!()
    };
    assert_eq!(compile, CompileStatus::Ok);
    let e = edit(
        &s,
        "chap.tex",
        "Sentence 3 about the chapter middle,",
        " indeed",
    );
    assert!(matches!(e, Event::ParagraphUpdate { .. }), "{e:?}");
}

/// Runs a session to its final layout; that layout and the hash of every page it ends with
/// (each `LayoutUpdate` lists only the pages it changed).
fn run_to_final(s: &Session) -> (Event, BTreeMap<i64, u64>) {
    let mut pages = BTreeMap::new();
    loop {
        let e = wait(s, 240, |e| matches!(e, Event::LayoutUpdate { .. }))
            .unwrap_or_else(|| panic!("no layout; convergence {:?}", s.convergence()));
        let Event::LayoutUpdate {
            pages_changed,
            pages_total,
            convergence,
            ..
        } = &e
        else {
            unreachable!()
        };
        for p in pages_changed {
            pages.insert(p.page, p.hash);
        }
        pages.retain(|n, _| *n <= *pages_total);
        if !is_provisional(&e) && !matches!(convergence, Convergence::Stale { .. }) {
            return (e, pages);
        }
    }
}

/// A finished first session on `build`, closed once its final layout is saved.
fn first_session(project: &Path, build: &Path) -> (Event, BTreeMap<i64, u64>) {
    let a = open_at(project, build, |_| {});
    let (la, pages) = run_to_final(&a);
    let Event::LayoutUpdate { pages_total, .. } = &la else {
        unreachable!()
    };
    let total = *pages_total;
    saved(build, |m| !m.layout.provisional && m.layout.pages == total);
    a.close();
    (la, pages)
}

fn first_layout(s: &Session) -> Event {
    wait(s, 120, |e| matches!(e, Event::LayoutUpdate { .. })).expect("no layout")
}

fn wait_ready(s: &Session) {
    wait(
        s,
        240,
        |e| matches!(e, Event::EngineState { state, .. } if state == "Ready"),
    )
    .expect("the live engine never got ready");
}

fn json<T: serde::Serialize>(v: &T) -> serde_json::Value {
    serde_json::to_value(v).unwrap()
}

/// The display list and fragments of a `ParagraphUpdate`, comparable across sessions.
fn rendered(e: &Event) -> (serde_json::Value, serde_json::Value) {
    match e {
        Event::ParagraphUpdate { dl, fragments, .. } => (json(dl), json(fragments)),
        other => panic!("not a paragraph update: {other:?}"),
    }
}

const MIDDLE: &str = "Sentence 3 about the chapter middle,";

#[test]
fn same_text_reopens_restored_and_exact() {
    let Some((root, project)) = project("same") else {
        return;
    };
    let build = root.join("build");
    let (la, pages_a) = first_session(&project, &build);
    let Event::LayoutUpdate {
        pages_total: total_a,
        placements: placements_a,
        eligible_paragraphs: eligible_a,
        ..
    } = &la
    else {
        unreachable!()
    };

    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    let lb = first_layout(&b);
    let Event::LayoutUpdate {
        restored,
        convergence,
        pages_changed,
        pages_total,
        placements,
        eligible_paragraphs,
        versions,
        ..
    } = &lb
    else {
        unreachable!()
    };
    assert!(*restored);
    assert_eq!(
        *convergence,
        Convergence::Converging {
            pass: 0,
            reasons: vec![RESTORED.into()]
        }
    );
    assert_eq!(versions.layout_version, 1);
    let pages_b: BTreeMap<i64, u64> = pages_changed.iter().map(|p| (p.page, p.hash)).collect();
    assert_eq!(pages_b, pages_a);
    assert_eq!(pages_total, total_a);
    assert_eq!(json(placements), json(placements_a));
    assert_eq!(eligible_paragraphs, eligible_a);

    wait_ready(&b);
    let eb = edit(&b, "chap.tex", MIDDLE, " indeed");
    match &eb {
        Event::ParagraphUpdate {
            status,
            context_stale,
            ..
        } => {
            assert_eq!(status, "ok");
            assert!(!context_stale);
        }
        other => panic!("the edit did not go live: {other:?}"),
    }

    let c = open_at(&project, &root.join("build-c"), |_| {});
    run_to_final(&c);
    wait_ready(&c);
    let ec = edit(&c, "chap.tex", MIDDLE, " indeed");
    assert_eq!(rendered(&eb), rendered(&ec));

    b.pause_background(false);
    let Event::LayoutUpdate {
        restored, versions, ..
    } = wait_layout(&b)
    else {
        unreachable!()
    };
    assert!(!restored);
    assert!(versions.layout_version >= 2);
}

#[test]
fn the_restored_pdf_is_valid_and_survives() {
    let Some((root, project)) = project("pdf") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);
    let (dir, _) = saved(&build, |m| !m.layout.provisional);
    let size = |p: &Path| std::fs::metadata(p).unwrap().len();
    let saved_size = size(&dir.join("main.pdf"));
    assert!(saved_size > 0);

    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    let Event::LayoutUpdate {
        restored,
        pdf_fallback,
        ..
    } = first_layout(&b)
    else {
        unreachable!()
    };
    assert!(restored);
    let layout1 = build.join("bg/layout-1.pdf");
    assert_eq!(size(&layout1), saved_size);
    if let Some(p) = pdf_fallback {
        assert_eq!(size(&p), saved_size);
    }
    b.pause_background(false);
    let Event::LayoutUpdate { versions, .. } = final_layout(&b) else {
        unreachable!()
    };
    let v = versions.layout_version;
    let t0 = Instant::now();
    while current_dir(&build.join("bg/restore")).as_ref() == Some(&dir) {
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "B's pass was never saved"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let (dir2, _) = saved(&build, |m| !m.layout.provisional);
    assert_eq!(
        size(&dir2.join("main.pdf")),
        size(&build.join(format!("bg/layout-{v}.pdf")))
    );
    if v < 4 {
        assert_eq!(
            size(&layout1),
            saved_size,
            "the restored PDF was overwritten"
        );
    }
    b.close();

    let d = open_at(&project, &build, |c| c.start_background_paused = true);
    let Event::LayoutUpdate { restored, .. } = first_layout(&d) else {
        unreachable!()
    };
    assert!(restored, "the save made after a restore is not restored");
}

#[test]
fn restore_layout_off_neither_loads_nor_saves() {
    let Some((root, project)) = project("off") else {
        return;
    };
    let build = root.join("build");
    let fresh = root.join("fresh");
    let a = open_at(&project, &fresh, |c| c.restore_layout = false);
    final_layout(&a);
    a.close();
    assert!(!fresh.join("bg/restore").exists());

    first_session(&project, &build);
    let before = current_dir(&build.join("bg/restore")).unwrap();
    let b = open_at(&project, &build, |c| c.restore_layout = false);
    let Event::LayoutUpdate {
        restored, passes, ..
    } = first_layout(&b)
    else {
        unreachable!()
    };
    assert!(!restored);
    assert!(passes >= 1);
    b.close();
    assert_eq!(current_dir(&build.join("bg/restore")), Some(before));
}

#[test]
fn an_edit_before_the_restore_lands_is_not_compiled_on_saved_rows() {
    let Some((root, project)) = project("race") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);
    let changed = chap_tex().replace("chapter middle", "changed middle");
    let again = "Sentence 3 about the changed middle,";

    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    b.set_document("chap.tex", &changed).unwrap();
    let Event::LayoutUpdate { restored, .. } = first_layout(&b) else {
        unreachable!()
    };
    assert!(restored);
    wait_ready(&b);
    let eb = edit(&b, "chap.tex", again, " indeed");

    let c = open_at(&project, &root.join("build-c"), |_| {});
    run_to_final(&c);
    c.set_document("chap.tex", &changed).unwrap();
    c.request_layout();
    final_layout(&c);
    wait_ready(&c);
    let ec = edit(&c, "chap.tex", again, " indeed");

    match &eb {
        Event::BackgroundScheduled { .. } => {}
        Event::ParagraphUpdate {
            context_stale: true,
            ..
        } => {}
        Event::ParagraphUpdate { .. } => assert_eq!(
            rendered(&eb),
            rendered(&ec),
            "a live result on rows the saved layout made for other text"
        ),
        other => panic!("{other:?}"),
    }
}

const BIB: &str = "@book{knuth1984,author={Donald E. Knuth},title={The {\\TeX}book},\
                   publisher={Addison-Wesley},year={1984}}\n";

#[test]
fn biblatex_server_starts_with_the_saved_bbl() {
    let Some((root, project)) = project("biblatex") else {
        return;
    };
    let main = format!(
        "\\documentclass{{article}}\n\\usepackage[backend=bibtex]{{biblatex}}\n\\addbibresource{{refs.bib}}\n\\begin{{document}}\nFirst paragraph cites the book~\\cite{{knuth1984}} in running text.\n\n{}\n\n\\printbibliography\n\\end{{document}}\n",
        filler(10, "second paragraph")
    );
    std::fs::write(project.join("main.tex"), main).unwrap();
    std::fs::write(project.join("refs.bib"), BIB).unwrap();
    let build = root.join("build");
    first_session(&project, &build);

    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    let Event::LayoutUpdate { restored, .. } = first_layout(&b) else {
        unreachable!()
    };
    assert!(restored);
    wait_ready(&b);
    let eb = edit(&b, "main.tex", "in running text", " More words");

    let c = open_at(&project, &root.join("build-c"), |_| {});
    run_to_final(&c);
    // C's first server had no .bbl; wait for the one that read the layout's
    wait(&c, 60, |e| {
        matches!(e, Event::EngineState { state, reason: Some(r), .. }
            if state == "Ready" && r.contains("bibliography"))
    })
    .expect("C never restarted with the bibliography");
    let ec = edit(&c, "main.tex", "in running text", " More words");
    assert_eq!(rendered(&eb), rendered(&ec));

    let (swap, _) = b.wait_for(
        Duration::from_millis(500),
        |e| matches!(e, Event::EngineState { reason: Some(r), .. } if r.contains("bibliography")),
    );
    assert!(
        swap.is_none(),
        "B restarted its server for the bibliography before any pass"
    );
}

/// The id of the span of `file` whose text contains `needle`.
fn span_id(s: &Session, file: &str, needle: &str) -> rtex_core::document::ParaId {
    let text = s.document_text(file).unwrap();
    s.spans(file)
        .into_iter()
        .find(|sp| text[sp.range.clone()].contains(needle))
        .unwrap_or_else(|| panic!("no span with {needle:?} in {file}"))
        .id
}

fn placement_of(e: &Event, id: rtex_core::document::ParaId) -> Option<serde_json::Value> {
    let Event::LayoutUpdate { placements, .. } = e else {
        unreachable!()
    };
    placements.iter().find(|p| p.par_id == id).map(json)
}

fn stale(e: &Event) -> bool {
    match e {
        Event::ParagraphUpdate { context_stale, .. } => *context_stale,
        other => panic!("not a live result: {other:?}"),
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        let ft = e.file_type().unwrap();
        if ft.is_dir() {
            copy_dir(&e.path(), &t);
        } else if ft.is_file() {
            // regular files only: the live engine's FIFO would block a copy forever
            std::fs::copy(e.path(), t).unwrap();
        }
    }
}

const INTRO: &str = "An introduction before the first section, long enough to fill a couple of lines on the page so it is a real paragraph of its own.";

#[test]
fn a_paragraph_changed_on_disk_restores_the_rest() {
    let Some((root, project)) = project("changed") else {
        return;
    };
    let main = main_tex().replace("\\section{One}", &format!("{INTRO}\n\n\\section{{One}}"));
    std::fs::write(project.join("main.tex"), &main).unwrap();
    let build = root.join("build");
    let a = open_at(&project, &build, |_| {});
    let (la, _) = run_to_final(&a);
    let heading = span_id(&a, "main.tex", "\\section{One}");
    let heading_a = placement_of(&la, heading).expect("the heading has a placement");
    saved(&build, |m| !m.layout.provisional);
    a.close();

    // the paragraph right after \section{One}, with no blank line between them
    std::fs::write(
        project.join("main.tex"),
        main.replace(
            "Sentence 0 about the first section,",
            "Sentence 0, rewritten, about the first section,",
        ),
    )
    .unwrap();
    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    let lb = first_layout(&b);
    assert!(is_restored(&lb));
    assert_eq!(
        placement_of(&lb, heading),
        Some(heading_a),
        "the heading kept its own rows"
    );
    let changed = span_id(&b, "main.tex", "rewritten");
    assert_eq!(placement_of(&lb, changed), None);
    let (diag, others) = b.wait_for(
        Duration::from_millis(500),
        |e| matches!(e, Event::Diagnostics { source, .. } if source == "background"),
    );
    // Ready can arrive during the diagnostics check. Preserve it for wait_ready.
    for event in others {
        b.requeue(event);
    }
    assert!(
        diag.is_none(),
        "saved diagnostics sent although a file changed"
    );

    wait_ready(&b);
    assert!(!stale(&edit(&b, "main.tex", "An introduction", " short")));
    assert!(stale(&edit(
        &b,
        "main.tex",
        "Sentence 3 about the equation,",
        " indeed"
    )));
    assert!(stale(&edit(&b, "chap.tex", MIDDLE, " indeed")));

    // the first pass gives what a fresh session gives on the same text
    let Event::LayoutUpdate { pages_changed, .. } = &lb else {
        unreachable!()
    };
    let mut pages_b: BTreeMap<i64, u64> = pages_changed.iter().map(|p| (p.page, p.hash)).collect();
    b.pause_background(false);
    let (_, later) = run_to_final(&b);
    pages_b.extend(later);
    let project_c = root.join("project-c");
    copy_dir(&project, &project_c);
    for f in ["main.tex", "chap.tex", "defs.tex"] {
        std::fs::write(project_c.join(f), b.document_text(f).unwrap()).unwrap();
    }
    let c = open_at(&project_c, &root.join("build-c"), |_| {});
    let (Event::LayoutUpdate { pages_total, .. }, pages_c) = run_to_final(&c) else {
        unreachable!()
    };
    pages_b.retain(|n, _| *n <= pages_total);
    assert_eq!(pages_b, pages_c);
}

#[test]
fn exporting_and_running_latexmk_preserve_fresh_context() {
    let Some((root, project)) = project("outputs") else {
        return;
    };
    let build = root.join("build");
    std::fs::write(project.join("main.log"), "old").unwrap();
    first_session(&project, &build);
    for ext in ["pdf", "aux", "log", "fls", "synctex.gz", "fdb_latexmk"] {
        std::fs::write(project.join(format!("main.{ext}")), "new output").unwrap();
    }
    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    assert!(is_restored(&first_layout(&b)));
    wait_ready(&b);
    assert!(!stale(&edit(&b, "chap.tex", MIDDLE, " indeed")));
}

#[test]
fn a_changed_figure_pdf_flags_everything() {
    let Some((root, project)) = project("inputs") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);
    std::fs::write(project.join("figure.pdf"), "data").unwrap();
    let b = open_at(&project, &build, |c| c.start_background_paused = true);
    assert!(is_restored(&first_layout(&b)));
    wait_ready(&b);
    assert!(stale(&edit(
        &b,
        "main.tex",
        "Sentence 3 about the first section,",
        " indeed"
    )));
}

#[test]
fn what_makes_a_normal_start() {
    let Some((root, project)) = project("refused") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);
    let edit_manifest = |dir: &Path, f: &dyn Fn(&mut serde_json::Value)| {
        let p = dir.join("manifest.json");
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        f(&mut v);
        std::fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
    };
    type Spoil = Box<dyn Fn(&Path, &Path)>;
    let cases: Vec<(&str, Spoil)> = vec![
        (
            "format",
            Box::new(move |d, _| {
                edit_manifest(d, &|v| {
                    v["format"] = (v["format"].as_u64().unwrap() + 1).into()
                })
            }),
        ),
        (
            "rtex version",
            Box::new(move |d, _| edit_manifest(d, &|v| v["rtex"] = "0.0.0".into())),
        ),
        (
            "support files",
            Box::new(move |d, _| edit_manifest(d, &|v| v["support"] = "other".into())),
        ),
        (
            "TeX installation",
            Box::new(move |d, _| {
                edit_manifest(d, &|v| {
                    let n = v["tex"]["lualatex"]["size"].as_u64().unwrap();
                    v["tex"]["lualatex"]["size"] = (n + 1).into();
                })
            }),
        ),
        (
            "missing directory",
            Box::new(|_, r| std::fs::write(r.join("current.json"), "{\"dir\":\"l-999\"}").unwrap()),
        ),
        (
            "truncated manifest",
            Box::new(|d, _| {
                let b = std::fs::read(d.join("manifest.json")).unwrap();
                std::fs::write(d.join("manifest.json"), &b[..b.len() / 2]).unwrap();
            }),
        ),
        (
            "missing capture",
            Box::new(|d, _| std::fs::remove_file(d.join("main.rtex.json")).unwrap()),
        ),
        (
            "damaged page file",
            Box::new(|d, _| std::fs::write(d.join("main.rtex-page1.bin"), b"junk").unwrap()),
        ),
        ("preamble", Box::new(|_, _| {})),
    ];
    for (name, spoil) in cases {
        eprintln!("[test] {name}");
        let b_build = root.join(format!("build-{}", name.replace(' ', "-")));
        copy_dir(&build, &b_build);
        let restore = b_build.join("bg/restore");
        spoil(&current_dir(&restore).unwrap(), &restore);
        if name == "preamble" {
            std::fs::write(project.join("defs.tex"), "\\newcommand{\\thing}{gadget}\n").unwrap();
        }
        let b = open_at(&project, &b_build, |_| {});
        let e = first_layout(&b);
        assert!(!is_restored(&e), "{name}: restored");
        let Event::LayoutUpdate {
            restored, passes, ..
        } = e
        else {
            unreachable!()
        };
        assert!(!restored && passes >= 1, "{name}");
        b.close();
    }
}

#[test]
fn a_failing_first_pass_keeps_the_restored_layout() {
    let Some((root, project)) = project("timeout") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);
    let b = open_at(&project, &build, |c| {
        c.start_background_paused = true;
        c.pass_timeout = Duration::from_millis(1);
    });
    assert!(is_restored(&first_layout(&b)));
    wait_ready(&b);
    b.pause_background(false);
    wait(&b, 240, |e| {
        matches!(
            e,
            Event::LayoutUpdate {
                compile: CompileStatus::Failed,
                ..
            }
        )
    })
    .expect("the timed-out pass did not report Failed");
    match edit(&b, "chap.tex", MIDDLE, " indeed") {
        Event::ParagraphUpdate { status, .. } => assert_eq!(status, "ok"),
        other => panic!("the restored layout is gone: {other:?}"),
    }
    assert_ne!(b.convergence(), Some(Convergence::Converged));
}

#[test]
fn restore_is_refused_for_another_project_or_main() {
    let Some((root, project)) = project("other") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);

    let other = root.join("project-2");
    copy_dir(&project, &other);
    let b_build = root.join("build-2");
    copy_dir(&build, &b_build);
    let b = open_at(&other, &b_build, |_| {});
    assert!(
        !is_restored(&first_layout(&b)),
        "restored another project's layout"
    );
    b.close();

    std::fs::write(
        project.join("alt.tex"),
        "\\documentclass{article}\n\\input{defs}\n\\begin{document}\n\\input{chap}\n\\end{document}\n",
    )
    .unwrap();
    let c_build = root.join("build-3");
    copy_dir(&build, &c_build);
    let c = open_at(&project, &c_build, |cfg| cfg.main_file = "alt.tex".into());
    assert!(
        !is_restored(&first_layout(&c)),
        "restored another main file's layout"
    );
}

#[test]
fn publishing_a_layout_never_writes_through_a_link() {
    let Some((root, project)) = project("through-link") else {
        return;
    };
    let build = root.join("build");
    first_session(&project, &build);
    let dir = current_dir(&build.join("bg/restore")).unwrap();
    // the open check passes and links the saved PDF as bg/layout-1.pdf, then the restore
    // fails: the session starts normally and its first pass publishes layout-1.pdf
    std::fs::remove_file(dir.join("main.rtex.json")).unwrap();
    let probe = root.join("probe.pdf");
    std::fs::hard_link(dir.join("main.pdf"), &probe).unwrap();
    let before = std::fs::read(&probe).unwrap();
    let b = open_at(&project, &build, |_| {});
    // the PDF is published before the layout's event is sent
    assert!(!is_restored(&first_layout(&b)));
    assert!(
        std::fs::read(&probe).unwrap() == before,
        "the saved PDF was rewritten in place"
    );
}

#[test]
fn an_unpublished_layout_pdf_is_not_saved() {
    let Some((root, project)) = project("unpublished") else {
        return;
    };
    let build = root.join("build");
    // every layout PDF copy fails: its name is taken by a directory
    for v in 1..=40 {
        std::fs::create_dir_all(build.join(format!("bg/layout-{v}.pdf"))).unwrap();
    }
    let s = open_at(&project, &build, |_| {});
    run_to_final(&s);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        current_dir(&build.join("bg/restore")),
        None,
        "saved a PDF the next pass rewrites"
    );
}
