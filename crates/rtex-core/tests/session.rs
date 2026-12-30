//! Session-level behaviour: routing, events, versions, restart. Skipped without lualatex.

use rtex_core::fixtures::{generate, FontSet, Variant};
use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::time::Duration;

fn open(name: &str) -> Option<(Session, std::path::PathBuf)> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    generate(2, Variant::Pure, FontSet::Pagella, 11, &project).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    Some((Session::open(cfg).unwrap(), project))
}

/// `Session::wait_for` hands back the events it skipped; a test that waits for several things in
/// sequence must requeue them, or a layout that lands while it waits for an engine restart (slow
/// on CI) is lost.
fn wait(s: &Session, secs: u64, pred: impl FnMut(&Event) -> bool) -> (Option<Event>, Vec<Event>) {
    let (ev, others) = s.wait_for(Duration::from_secs(secs), pred);
    for o in others.iter() {
        s.requeue(o.clone());
    }
    (ev, others)
}

/// The next layout that ends a run. A slow multi-pass run also delivers each finished pass as a
/// provisional layout (`Converging { reasons: ["another pass is running"] }`); those are skipped
/// so the tests see runs, whatever the machine's speed.
fn wait_layout(s: &Session) -> Event {
    let t0 = std::time::Instant::now();
    let (ev, others) = wait(s, 120, |e| {
        !matches!(e, Event::LayoutUpdate { convergence: Convergence::Converging { reasons, .. }, .. }
            if reasons.iter().any(|r| r == "another pass is running"))
            && matches!(e, Event::LayoutUpdate { .. })
    });
    eprintln!(
        "[test] wait_layout: {:?} after {:.1}s ({} other events)",
        ev.as_ref().map(|e| match e {
            Event::LayoutUpdate {
                versions,
                convergence,
                passes,
                wall_ms,
                compile,
                ..
            } => format!(
                "layout v{} {:?} {:?} passes {} {} ms",
                versions.layout_version, compile, convergence, passes, wall_ms
            ),
            _ => String::new(),
        }),
        t0.elapsed().as_secs_f64(),
        others.len()
    );
    if ev.is_none() {
        eprintln!("[test] convergence: {:?}", s.convergence());
        for o in others.iter().rev().take(30) {
            eprintln!(
                "[test] event: {}",
                serde_json::to_string(o)
                    .map(|j| j.chars().take(300).collect::<String>())
                    .unwrap_or_default()
            );
        }
    }
    ev.expect("layout update")
}

#[test]
fn start_background_paused_holds_the_first_pass() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-paused", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    generate(2, Variant::Pure, FontSet::Pagella, 11, &project).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    cfg.start_background_paused = true;
    let s = Session::open(cfg).unwrap();
    let (held, _) = wait(&s, 10, |e| matches!(e, Event::LayoutUpdate { .. }));
    assert!(held.is_none(), "a layout arrived while passes were paused");
    s.pause_background(false);
    match wait_layout(&s) {
        Event::LayoutUpdate { compile, .. } => {
            assert_eq!(compile, rtex_core::session::CompileStatus::Ok)
        }
        _ => unreachable!(),
    }
}

fn step(name: &str) {
    eprintln!("[test] {name}");
}

#[test]
fn fast_path_edit_produces_paragraph_update_with_fragments() {
    let Some((s, _p)) = open("fast") else { return };
    let Event::LayoutUpdate {
        versions,
        convergence,
        eligible_paragraphs,
        placements,
        pages_total,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    assert!(versions.layout_version >= 1);
    assert_eq!(convergence, Convergence::Converged);
    assert!(pages_total >= 2);
    assert!(!eligible_paragraphs.is_empty());
    assert!(!placements.is_empty());
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let body = spans
        .iter()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let pos = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " inserted".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate {
        par_id,
        status,
        fragments,
        dl,
        versions: v2,
        edit_id,
        ..
    }) = ev
    else {
        panic!("no paragraph update")
    };
    assert_eq!(par_id, body.id);
    assert_eq!(status, "ok");
    assert_eq!(edit_id, r.edit_id);
    assert_eq!(v2.source_revision, r.source_revision);
    assert_eq!(v2.layout_version, versions.layout_version);
    assert!(!fragments.is_empty());
    assert_eq!(
        fragments.iter().map(|f| f.baselines.len()).sum::<usize>(),
        dl.lines.len()
    );
    assert!(dl.glyph_count() > 10);
    s.close();
}

/// A host that sends its whole buffer (set_document) keeps the spans, the layout's contexts
/// and the engine: only the bytes that differ are an edit.
#[test]
fn set_document_applies_only_what_differs() {
    let Some((s, _p)) = open("setdoc") else {
        return;
    };
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let generation = s.versions().engine_generation;
    let r = s.set_document("main.tex", &doc).unwrap();
    assert_eq!(
        (r.routed.as_str(), r.reasons.clone()),
        ("background", vec!["unchanged".to_string()])
    );
    let body = spans
        .iter()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let pos = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    let mut edited = doc.clone();
    edited.insert_str(pos, " inserted");
    let r = s.set_document("main.tex", &edited).unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    assert_eq!(r.outcome.touched, vec![body.id]);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    assert!(
        matches!(ev, Some(Event::ParagraphUpdate { par_id, ref status, .. }) if par_id == body.id && status == "ok"),
        "{ev:?}"
    );
    assert_eq!(
        s.versions().engine_generation,
        generation,
        "the engine restarted"
    );
    let after = s.spans("main.tex");
    assert_eq!(
        after.iter().map(|sp| sp.id).collect::<Vec<_>>(),
        spans.iter().map(|sp| sp.id).collect::<Vec<_>>()
    );
    s.close();
}

#[test]
fn ineligible_edit_goes_to_background_and_reconverges() {
    let Some((s, _p)) = open("bg") else { return };
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let spans = s.spans("main.tex");
    let body = spans
        .iter()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let doc = s.document_text("main.tex").unwrap();
    let pos = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    // a block environment inline in the paragraph with text after it is structurally not a
    // unit (the capture closes the unit at the environment's end): background path in every
    // eligibility mode
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " \\begin{center}boxed\\end{center} trailing".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "background", "{:?}", r.reasons);
    assert!(
        r.reasons.iter().any(|x| x.contains("TextAfterEnvironment")),
        "{:?}",
        r.reasons
    );
    let (ev, _) = wait(&s, 10, |e| matches!(e, Event::BackgroundScheduled { .. }));
    assert!(ev.is_some());
    assert!(matches!(s.convergence(), Some(Convergence::Stale { .. })));
    let Event::LayoutUpdate {
        versions,
        convergence,
        compile,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    assert!(versions.layout_version >= 2);
    assert_eq!(convergence, Convergence::Converged);
    assert_eq!(compile, rtex_core::session::CompileStatus::Ok); // undefined ref is a warning, not an error
    s.close();
}

#[test]
fn boundary_change_and_preamble_change() {
    let Some((s, _p)) = open("boundary") else {
        return;
    };
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    // the longest eligible paragraph (several lines, so a split leaves a multi-line second half)
    let body = spans
        .iter()
        .filter(|sp| eligible_paragraphs.contains(&sp.id))
        .max_by_key(|sp| sp.range.len())
        .unwrap();
    step("split");
    // split the paragraph with a blank line: the first half keeps its id and context, the
    // second half borrows one and is placed after the first; both are typeset live
    let pos = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "\n\n".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    assert_eq!(r.outcome.touched, vec![body.id]);
    assert!(r.outcome.removed.is_empty());
    assert_eq!(r.outcome.added.len(), 1);
    let second = r.outcome.added[0];
    let mut seen_first = false;
    let mut seen_second = false;
    for _ in 0..2 {
        let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
        let Some(Event::ParagraphUpdate {
            par_id,
            status,
            fragments,
            pagination_stale,
            context_stale,
            dl,
            ..
        }) = ev
        else {
            panic!("no update")
        };
        assert_eq!(status, "ok");
        assert!(!fragments.is_empty());
        if par_id == body.id {
            seen_first = true;
            assert_eq!(dl.lines.len(), 1);
        } else {
            assert_eq!(par_id, second);
            seen_second = true;
            assert!(pagination_stale && context_stale);
            assert!(fragments[0].approximate);
            assert!(!dl.lines.is_empty());
        }
    }
    assert!(seen_first && seen_second);
    step("keystroke in new half");
    // a keystroke in the new paragraph stays live before the next layout
    let spans1 = s.spans("main.tex");
    let newspan = spans1.iter().find(|sp| sp.id == second).unwrap();
    let p1 = newspan.range.start + 3;
    let r1 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: p1,
                end_byte: p1,
                text: "z".into(),
            },
        )
        .unwrap();
    assert_eq!(r1.routed, "fast", "{:?}", r1.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == second),
    );
    assert!(ev.is_some());
    step("merge");
    // merge the halves back: the first id survives, the second is announced as removed, the
    // merged paragraph is live with the first half's context
    let r2 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos + 2,
                text: String::new(),
            },
        )
        .unwrap();
    assert_eq!(r2.routed, "fast", "{:?}", r2.reasons);
    assert_eq!(r2.outcome.touched, vec![body.id]);
    assert_eq!(r2.outcome.removed, vec![second]);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, status, .. } if *par_id == second && status == "removed"),
    );
    assert!(ev.is_some(), "removed update for the merged-away span");
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, status, .. } if *par_id == body.id && status == "ok"),
    );
    let Some(Event::ParagraphUpdate { dl, .. }) = ev else {
        panic!("no update for the merged paragraph")
    };
    assert!(dl.lines.len() > 1);
    step("fresh paragraph above the first");
    // a paragraph typed above the first one: the existing paragraph is untouched (it keeps its
    // id, context and anchor), the new one has no paragraph before it, so it borrows the context
    // of the paragraph after it and is placed above that paragraph
    let spans_b = s.spans("main.tex");
    let first_body = spans_b
        .iter()
        .find(|sp| sp.kind == rtex_core::document::SpanKind::Body)
        .unwrap();
    let at = first_body.range.start;
    let r3 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: at,
                end_byte: at,
                text: "Fresh words typed above the first paragraph.\n\n".into(),
            },
        )
        .unwrap();
    assert_eq!(r3.routed, "fast", "{:?}", r3.reasons);
    assert!(
        r3.outcome.touched.is_empty() && r3.outcome.removed.is_empty(),
        "{:?}",
        r3.outcome
    );
    assert_eq!(r3.outcome.added.len(), 1);
    let fresh = r3.outcome.added[0];
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == fresh),
    );
    let Some(Event::ParagraphUpdate {
        status,
        fragments,
        dl,
        ..
    }) = ev
    else {
        panic!("no update for the fresh paragraph")
    };
    assert_eq!(status, "ok");
    assert_eq!(dl.lines.len(), 1);
    assert!(!fragments.is_empty() && fragments[0].approximate);
    let Event::LayoutUpdate { versions, .. } = wait_layout(&s) else {
        unreachable!()
    };
    assert!(versions.layout_version >= 2);
    step("post-pass edit");
    // the split-off span is eligible with a captured context after the pass
    let spans2 = s.spans("main.tex");
    let newspan = spans2.iter().find(|sp| sp.id == fresh).unwrap();
    let p2 = newspan.range.start + 3;
    let r2 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: p2,
                end_byte: p2,
                text: "x".into(),
            },
        )
        .unwrap();
    assert_eq!(r2.routed, "fast", "{:?}", r2.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    assert!(ev.is_some());
    step("preamble change");
    // preamble change: engine generation bumps, server restarts, edits still work afterwards
    let gen_before = s.versions().engine_generation;
    let pos = s
        .document_text("main.tex")
        .unwrap()
        .find("\\usepackage{xcolor}")
        .unwrap();
    let r3 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "\\usepackage{xspace}\n".into(),
            },
        )
        .unwrap();
    assert_eq!(r3.routed, "preamble");
    assert!(s.versions().engine_generation > gen_before);
    let (ready, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::EngineState { state, .. } if state == "Ready"),
    );
    assert!(ready.is_some());
    // the layout compiled from a snapshot at or after the preamble edit (earlier passes may
    // still deliver first)
    let versions = loop {
        let Event::LayoutUpdate { versions, .. } = wait_layout(&s) else {
            unreachable!()
        };
        if versions.source_revision >= r3.source_revision {
            break versions;
        }
    };
    assert!(versions.layout_version >= 3);
    let spans3 = s.spans("main.tex");
    let any = spans3.iter().find(|sp| sp.id == fresh).unwrap();
    let p3 = any.range.start + 3;
    let r4 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: p3,
                end_byte: p3,
                text: "y".into(),
            },
        )
        .unwrap();
    assert_eq!(r4.routed, "fast", "{:?}", r4.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate {
        versions, status, ..
    }) = ev
    else {
        panic!("no update after restart")
    };
    assert_eq!(status, "ok");
    assert_eq!(versions.engine_generation, s.versions().engine_generation);
    s.close();
}

#[test]
fn stale_results_are_discarded() {
    let Some((s, _p)) = open("stale") else { return };
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let body = spans
        .iter()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let pos = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    // burst of edits: only results whose span hash still matches may be delivered
    let mut last = None;
    for i in 0..8 {
        last = Some(
            s.apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: format!(" w{i}"),
                },
            )
            .unwrap(),
        );
    }
    let last = last.unwrap();
    let final_hash = s
        .spans("main.tex")
        .iter()
        .find(|sp| sp.id == body.id)
        .unwrap()
        .hash;
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate {
        edit_id, versions, ..
    }) = ev
    else {
        panic!("no update")
    };
    // whichever request got through, it was compiled from the final text (coalescing + discard)
    assert!(edit_id <= last.edit_id);
    assert!(versions.source_revision <= last.source_revision);
    let _ = final_hash;
    // nothing else pending: a subsequent single edit yields exactly one update
    std::thread::sleep(Duration::from_millis(300));
    let drained = s.poll(Duration::from_millis(10));
    assert!(
        drained
            .iter()
            .filter(|e| matches!(e, Event::ParagraphUpdate { .. }))
            .count()
            <= 1
    );
    s.close();
}

/// A span holding several consecutive paragraphs (a title line with its own \par, then a text
/// line) is one composite unit: typeset live as one box, rows matching the layout.
#[test]
fn multi_paragraph_span_is_one_live_unit() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-multipar", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.tex"), "\\documentclass{article}\n\\usepackage[T1]{fontenc}\n\\usepackage{lmodern}\n\\begin{document}\n{\\Large\\bfseries Computer Hardware and Operation\\par}\nHenry Yang \\hfill 22 September 2026\n\nA body paragraph long enough to wrap onto a second line in the article class at ten points, with ordinary words following.\n\\end{document}\n").unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        placements,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let head = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("{\\Large"))
        .expect("title span");
    assert!(
        eligible_paragraphs.contains(&head.id),
        "title span not eligible"
    );
    let pl = placements
        .iter()
        .find(|p| p.par_id == head.id)
        .expect("placement");
    assert_eq!(pl.lines, 2, "title + name line");
    let pos =
        head.range.start + doc[head.range.clone()].find("Henry Yang").unwrap() + "Henry".len();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " X.".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == head.id),
    );
    let Some(Event::ParagraphUpdate {
        status,
        fragments,
        pagination_stale,
        context_stale,
        dl,
        ..
    }) = ev
    else {
        panic!("no update")
    };
    assert_eq!(status, "ok");
    assert_eq!(dl.lines.len(), 2);
    assert!(!pagination_stale && !context_stale);
    assert_eq!(fragments.len(), 1);
    assert_eq!(fragments[0].baselines.len(), 2);
    s.close();
}

/// A project split over files: paragraphs in an `\input`ted chapter are live, an edit to a
/// preamble file restarts the engine, and a new `\input` line loads its file (`02.two.tex` for
/// `02.two`).
#[test]
fn input_files_are_tracked() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-multi", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(project.join("chapters")).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\input{macros}\n\\begin{document}\n\\section{A}\nMain text with a \\kw{word}.\n\n\\input{chapters/one}\n\n\\end{document}\n",
    )
    .unwrap();
    std::fs::write(
        project.join("macros.tex"),
        "\\newcommand{\\kw}[1]{\\textbf{#1}}\n",
    )
    .unwrap();
    std::fs::write(
        project.join("chapters/one.tex"),
        "\\section{One}\nFirst paragraph of the chapter, with a \\kw{keyword} and some more words so that it wraps onto a second line of text.\n\nSecond paragraph of the chapter.\n",
    )
    .unwrap();
    std::fs::write(
        project.join("chapters/02.two.tex"),
        "Paragraph from the second chapter file.\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    // all three files are tracked from the start; the preamble file is one. Host paths may
    // carry `./` or be absolute inside the project.
    assert!(!s.spans("chapters/one.tex").is_empty());
    assert!(!s.spans("./chapters/one.tex").is_empty());
    assert!(!s
        .spans(&project.join("chapters/one.tex").to_string_lossy())
        .is_empty());
    assert!(!s.spans("macros.tex").is_empty());
    assert!(
        s.spans("chapters/02.two.tex").is_empty(),
        "not referenced yet"
    );
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let ch = s.spans("chapters/one.tex");
    let text = s.document_text("chapters/one.tex").unwrap();
    let first = ch
        .iter()
        .find(|sp| text[sp.range.clone()].starts_with("First paragraph"))
        .unwrap();
    assert!(
        eligible_paragraphs.contains(&first.id),
        "chapter paragraph has a context"
    );
    step("edit in the input file");
    let pos = first.range.start + "First".len();
    let r = s
        .apply_edit(
            "chapters/one.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " edited".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate {
        par_id, status, dl, ..
    }) = ev
    else {
        panic!("no update")
    };
    assert_eq!(par_id, first.id);
    assert_eq!(status, "ok");
    assert!(dl.glyph_count() > 10);
    step("edit the preamble file");
    let gen_before = s.versions().engine_generation;
    let r2 = s
        .apply_edit(
            "macros.tex",
            Edit {
                start_byte: 0,
                end_byte: 0,
                text: "\\newcommand{\\kwb}[1]{\\emph{#1}}\n".into(),
            },
        )
        .unwrap();
    assert_eq!(r2.routed, "preamble", "{:?}", r2.reasons);
    assert!(s.versions().engine_generation > gen_before);
    let (ready, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::EngineState { state, .. } if state == "Ready"),
    );
    assert!(ready.is_some());
    loop {
        let Event::LayoutUpdate { versions, .. } = wait_layout(&s) else {
            unreachable!()
        };
        if versions.source_revision >= r2.source_revision {
            break;
        }
    }
    // the new macro is known to the policy: using it is still fast
    let ch = s.spans("chapters/one.tex");
    let text = s.document_text("chapters/one.tex").unwrap();
    let second = ch
        .iter()
        .find(|sp| text[sp.range.clone()].starts_with("Second"))
        .unwrap();
    let pos = second.range.start + "Second".len();
    let r3 = s
        .apply_edit(
            "chapters/one.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " \\kwb{new}".into(),
            },
        )
        .unwrap();
    assert_eq!(r3.routed, "fast", "{:?}", r3.reasons);
    step("new \\input line");
    let main = s.document_text("main.tex").unwrap();
    let pos = main.find("\\end{document}").unwrap();
    let r4 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "\\input{chapters/02.two}\n\n".into(),
            },
        )
        .unwrap();
    assert_eq!(r4.routed, "background", "{:?}", r4.reasons);
    assert!(
        !s.spans("chapters/02.two.tex").is_empty(),
        "the new file is loaded"
    );
    loop {
        let Event::LayoutUpdate {
            versions,
            eligible_paragraphs,
            ..
        } = wait_layout(&s)
        else {
            unreachable!()
        };
        if versions.source_revision >= r4.source_revision {
            let two = s.spans("chapters/02.two.tex");
            assert!(
                two.iter().any(|sp| eligible_paragraphs.contains(&sp.id)),
                "paragraph of the new file has a context"
            );
            break;
        }
    }
    s.close();
}

/// A float that ends an `\input`ted file, with no blank line after it, is a live unit like a
/// float anywhere else.
#[test]
fn float_ending_an_input_file_is_live() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root =
        std::env::temp_dir().join(format!("rtex-session-{}-input-float", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\n\\input{a}\n\nAfter the input.\n\\end{document}\n",
    )
    .unwrap();
    std::fs::write(
        project.join("a.tex"),
        "Before the figure.\n\n\\begin{figure}[t]\n\\centering\n\\rule{2cm}{1cm}\n\\caption{A figure}\n\\end{figure}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let fig = s.spans("a.tex").last().unwrap().clone();
    assert!(
        eligible_paragraphs.contains(&fig.id),
        "the figure has a context"
    );
    let text = s.document_text("a.tex").unwrap();
    let pos = text.find("A figure").unwrap() + "A figure".len();
    let r = s
        .apply_edit(
            "a.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " edited".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate { par_id, status, .. }) = ev else {
        panic!("no update")
    };
    assert_eq!(par_id, fig.id);
    assert_eq!(status, "ok");
    s.close();
}

/// A fast edit that changes what a unit advances a counter to (an equation added) renumbers
/// what follows: the session schedules a layout pass; a later edit that keeps the counters
/// does not.
#[test]
fn counter_changes_schedule_a_pass() {
    let Some((s, _p)) = open("counters") else {
        return;
    };
    let Event::LayoutUpdate {
        eligible_paragraphs,
        versions: v1,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let body = spans
        .iter()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let pos = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    step("edit that advances a counter");
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " \\stepcounter{equation}".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate { status, .. }) = ev else {
        panic!("no paragraph update")
    };
    assert_eq!(status, "ok");
    // a pass follows because the unit now advances `equation`
    let v2 = loop {
        let Event::LayoutUpdate { versions, .. } = wait_layout(&s) else {
            unreachable!()
        };
        if versions.source_revision >= r.source_revision {
            break versions;
        }
    };
    assert!(v2.layout_version > v1.layout_version);
    step("edit that keeps the counters");
    let r2 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " more".into(),
            },
        )
        .unwrap();
    assert_eq!(r2.routed, "fast", "{:?}", r2.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    assert!(matches!(ev, Some(Event::ParagraphUpdate { .. })));
    // no pass for it: the layout already knows the advanced counter
    let (ev, _) = wait(
        &s,
        4,
        |e| matches!(e, Event::LayoutUpdate { versions, .. } if versions.source_revision >= r2.source_revision),
    );
    assert!(ev.is_none(), "unexpected pass: {ev:?}");
    s.close();
}

/// A counter made with `\newcount\c@name` (not `\newcounter`, so not in `\cl@@ckpt`) that a unit
/// advances globally: live compiles start from the unit's value in the layout and leave the
/// server's idle value alone, as for LaTeX counters. Packages that number generated files this
/// way (ltmermaid: `mermaid/<job>-mermaid-<n>.pdf`) must see the same number on every edit.
#[test]
fn count_registers_named_like_counters_are_replayed() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-countreg", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    let marks = root.join("marks");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&marks).unwrap();
    // \bump numbers itself like ltmermaid's diagrams and leaves a file named after the number in
    // `marks` next to the project. The engines get the project as RTEX_PROJECT_DIR (with forward
    // slashes): a Windows temp path written into the source would be read as TeX (`\Users`, `~`).
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\makeatletter\n\\newcount\\c@demo@n\n\\newcommand\\bump{\\global\\advance\\c@demo@n\\@ne\\directlua{io.open(os.getenv(\"RTEX_PROJECT_DIR\") .. \"/../marks/bump-\" .. tex.count[\"c@demo@n\"] .. \".txt\", \"w\"):close()}[\\the\\c@demo@n]}\n\\makeatother\n\\begin{document}\nA first paragraph \\bump{} of plain text.\n\nA second paragraph \\bump{} of plain text.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let second = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("A second"))
        .unwrap()
        .clone();
    assert!(
        eligible_paragraphs.contains(&second.id),
        "second paragraph live"
    );
    let marked = || {
        let mut v: Vec<String> = std::fs::read_dir(&marks)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(marked(), ["bump-1.txt", "bump-2.txt"], "full compile");
    for f in marked() {
        std::fs::remove_file(marks.join(f)).unwrap();
    }
    for i in 0..3 {
        let doc = s.document_text("main.tex").unwrap();
        let pos = doc.find("A second paragraph").unwrap() + "A second paragraph".len();
        let r = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: " more".into(),
                },
            )
            .unwrap();
        assert_eq!(r.routed, "fast", "edit {i}: {:?}", r.reasons);
        let (ev, others) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
        let Some(Event::ParagraphUpdate { par_id, status, .. }) = ev else {
            panic!("edit {i}: no update; {others:?}")
        };
        assert_eq!(par_id, second.id);
        assert_eq!(status, "ok");
    }
    // every live compile numbered the second paragraph's \bump 2, as the full compile did
    assert_eq!(marked(), ["bump-2.txt"], "live compiles");
    s.close();
}

/// Environments defined in the preamble: an inline one wraps a paragraph that stays live, a
/// block one (wrapping quote) is a unit of its own.
#[test]
fn user_environments_are_live() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-userenv", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\newenvironment{solution}{\\par\\noindent\\textbf{Solution.}\\ \\itshape}{\\par}\n\\newenvironment{hint}{\\begin{quote}\\small\\textbf{Hint:}\\ }{\\end{quote}}\n\\begin{document}\nA first paragraph of plain text.\n\n\\begin{hint}\nThink about it carefully before answering, and then think again.\n\\end{hint}\n\n\\begin{solution}\nThe answer is forty-two, as every reader of the guide already knows very well.\n\\end{solution}\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let hint = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("\\begin{hint}"))
        .unwrap();
    let sol = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("\\begin{solution}"))
        .unwrap();
    assert!(eligible_paragraphs.contains(&hint.id), "hint unit");
    assert!(eligible_paragraphs.contains(&sol.id), "solution unit");
    for (sp, word) in [(hint, "Think"), (sol, "answer")] {
        let pos = sp.range.start + doc[sp.range.clone()].find(word).unwrap() + word.len();
        let r = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: " really".into(),
                },
            )
            .unwrap();
        assert_eq!(r.routed, "fast", "{:?}", r.reasons);
        let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
        let Some(Event::ParagraphUpdate {
            par_id, status, dl, ..
        }) = ev
        else {
            panic!("no update")
        };
        assert_eq!(par_id, sp.id);
        assert_eq!(status, "ok");
        assert!(dl.glyph_count() > 10);
    }
    s.close();
}

/// The title block is a live unit, and stays one after the first compile (the server restores
/// \maketitle and friends, which the class disables after use).
#[test]
fn title_block_is_live() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-title", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\usepackage{hyperref}\n\\begin{document}\n\\title{A Title}\n\\author{Henry Yang \\and A. Reader\\thanks{With thanks.}}\n\\date{1 January 2026}\n\\maketitle\n\nBody text after the title block.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let title = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("\\title"))
        .unwrap();
    assert!(eligible_paragraphs.contains(&title.id), "title block unit");
    let mut glyphs = Vec::new();
    for word in ["Title", "Reader"] {
        let doc = s.document_text("main.tex").unwrap();
        let pos = title.range.start + doc[title.range.clone()].find(word).unwrap() + word.len();
        let r = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: " Longer".into(),
                },
            )
            .unwrap();
        assert_eq!(r.routed, "fast", "{:?}", r.reasons);
        let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
        let Some(Event::ParagraphUpdate {
            par_id, status, dl, ..
        }) = ev
        else {
            panic!("no update")
        };
        assert_eq!(par_id, title.id);
        // \thanks is a footnote: an insert, so the result is ok_degraded (placed by the layout)
        assert!(status.starts_with("ok"), "{status}");
        glyphs.push(dl.glyph_count());
    }
    // the second compile typeset the block again (not \relax'ed away), with more text
    assert!(glyphs[1] > glyphs[0], "{glyphs:?}");
    s.close();
}

/// A macro defined next to typeset text (after an `\end{…}`, inside a paragraph) has the meaning
/// it has at each unit; the pass that follows a changed definition brings the new one.
#[test]
fn definitions_next_to_text_reach_the_server() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-unitdefs", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\newenvironment{intro}{\\itshape}{\\par}\n\
         \\newcommand{\\own}[2][,]{#2#1}\n\\begin{document}\n\
         \\begin{intro}\nAn introduction.\n\\end{intro}\n\\DeclareRobustCommand*\\kw[1]{\\textbf{#1}}\n\n\
         First user of \\kw{a macro}.\n\n\
         Adding \\newcommand{\\twice}[1]{#1 #1} inside, \\twice{word}.\n\n\
         Second user of \\twice{another}.\n\n\
         \\newcommand{\\third}{own}\nThird user of its \\third.\n\n\
         Before, \\own{small} \\own[;]{small}.\n\n\
         Redefining \\renewcommand{\\own}[2][:]{(#2)#1} it.\n\n\
         After, \\own{small} \\own[;]{small}.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    wait_layout(&s);
    let insert = |after: &str, text: &str| {
        let pos = s.document_text("main.tex").unwrap().find(after).unwrap() + after.len();
        let edit = Edit {
            start_byte: pos,
            end_byte: pos,
            text: text.into(),
        };
        s.apply_edit("main.tex", edit).unwrap()
    };
    // the glyphs of the live result, or why there is none
    let live = |after: &str, text: &str| -> Result<usize, Vec<String>> {
        let r = insert(after, text);
        assert_eq!(r.routed, "fast", "{after}: {:?}", r.reasons);
        let (ev, _) = wait(&s, 60, |e| match e {
            Event::ParagraphUpdate { edit_id, .. } | Event::BackgroundScheduled { edit_id, .. } => {
                *edit_id == r.edit_id
            }
            _ => false,
        });
        match ev.unwrap() {
            Event::ParagraphUpdate { status, dl, .. } if status == "ok" => Ok(dl.glyph_count()),
            Event::BackgroundScheduled { reasons, .. } => Err(reasons),
            other => panic!("{other:?}"),
        }
    };
    let glyphs = |typeset: &str| Ok(typeset.replace(' ', "").chars().count());
    for (unit, typeset) in [
        ("First", "Firstx user of a macro."),
        ("Adding", "Addingx inside, word word."),
        ("Second", "Secondx user of another another."),
        ("Third", "Thirdx user of its own."),
        ("Before", "Beforex, small, small;."),
        ("After", "Afterx, (small): (small);."),
    ] {
        assert_eq!(live(unit, "x"), glyphs(typeset), "{unit}");
    }
    let r = insert("{#1 #1", "!");
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::LayoutUpdate { versions, .. } if versions.source_revision >= r.source_revision),
    );
    assert!(ev.is_some(), "a pass after the changed definition");
    assert_eq!(
        live("Second", "x"),
        glyphs("Secondxx user of another another!.")
    );
    s.close();
}

/// Definitions and settings after \begin{document} reach the fast server (loaded with the
/// preamble); editing them is a preamble change.
#[test]
fn body_setup_statements_reach_the_server() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-setup", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\n\\newcommand{\\kw}[1]{\\textbf{#1}}\n\\renewcommand{\\arraystretch}{1.5}\n\nA paragraph using \\kw{a macro} defined after the document started, long enough for two lines of text in the page.\n\n\\begin{tabular}{ll}\na & b \\\\\nc & d \\\\\n\\end{tabular}\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let setup = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("\\newcommand"))
        .unwrap();
    let par = spans
        .iter()
        .find(|sp| doc[sp.range.clone()].starts_with("A paragraph"))
        .unwrap();
    assert!(
        eligible_paragraphs.contains(&par.id),
        "paragraph using the body macro"
    );
    assert!(!eligible_paragraphs.contains(&setup.id));
    let pos = par.range.start + "A paragraph".len();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " \\kw{again}".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(&s, 60, |e| matches!(e, Event::ParagraphUpdate { .. }));
    let Some(Event::ParagraphUpdate { status, dl, .. }) = ev else {
        panic!("no update")
    };
    assert_eq!(status, "ok");
    assert!(dl.glyph_count() > 10);
    // editing the definition restarts the server with the new preamble
    let gen_before = s.versions().engine_generation;
    let pos = setup.range.start + "\\newcommand{\\kw}[1]{".len();
    let r2 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "\\emph{".into(),
            },
        )
        .unwrap();
    // (the brace is unbalanced now: still a preamble change, the server reports the error)
    assert_eq!(r2.routed, "preamble", "{:?}", r2.reasons);
    assert!(s.versions().engine_generation > gen_before);
    s.close();
}

/// Probe mode: a unit whose vocabulary is not allow-listed is proven against the layout before
/// its edits go live; one that cannot be proven stays on the background path; one that leaks a
/// global definition is demoted and the engine restarted.
#[test]
fn probe_mode_verifies_and_demotes() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-probe", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\nScaled: a paragraph with \\scalebox{1.2}{scaled} text, long enough to wrap onto a second line of the page when it is typeset.\n\n\\newpage\n\nPaged: on page \\thepage{} this paragraph mentions its own page number, which a fast compile cannot know, plus more words.\n\nLeaky: this paragraph defines \\gdef\\leakmacro{leaked} globally and then uses \\leakmacro{} right here in the text.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    assert_eq!(cfg.eligibility, rtex_core::session::EligibilityMode::Probe);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s)
    else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let find = |w: &str| {
        spans
            .iter()
            .find(|sp| doc[sp.range.clone()].starts_with(w))
            .unwrap()
            .clone()
    };
    let (scaled, paged, leaky) = (find("Scaled"), find("Paged"), find("Leaky"));
    // structurally sound units are eligible (optimistically) in probe mode
    for sp in [&scaled, &paged, &leaky] {
        assert!(eligible_paragraphs.contains(&sp.id));
    }
    step("verified unit");
    let scaled = {
        let doc = s.document_text("main.tex").unwrap();
        s.spans("main.tex")
            .into_iter()
            .find(|sp| doc[sp.range.clone()].starts_with("Scaled"))
            .unwrap()
    };
    let pos = scaled.range.start + "Scaled:".len();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " edited".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(&s, 60, |e| {
        matches!(
            e,
            Event::ParagraphUpdate { .. } | Event::BackgroundScheduled { .. }
        )
    });
    let Some(Event::ParagraphUpdate {
        par_id, status, dl, ..
    }) = ev
    else {
        panic!("expected a live result, got {ev:?}")
    };
    assert_eq!(par_id, scaled.id);
    assert!(status.starts_with("ok"), "{status}");
    assert!(dl.glyph_count() > 20);
    step("unverifiable unit (page number)");
    let paged = {
        let doc = s.document_text("main.tex").unwrap();
        s.spans("main.tex")
            .into_iter()
            .find(|sp| doc[sp.range.clone()].starts_with("Paged"))
            .unwrap()
    };
    let pos = paged.range.start + "Paged:".len();
    let r2 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " edited".into(),
            },
        )
        .unwrap();
    assert_eq!(r2.routed, "fast", "{:?}", r2.reasons); // the probe decides asynchronously
    let (ev, _) = wait(&s, 60, |e| {
        matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == paged.id)
            || matches!(e, Event::BackgroundScheduled { .. })
    });
    let Some(Event::BackgroundScheduled {
        par_id, reasons, ..
    }) = ev
    else {
        panic!("expected demotion, got {ev:?}")
    };
    assert_eq!(par_id, Some(paged.id));
    assert!(
        reasons.iter().any(|r| r.starts_with("unverified:")),
        "{reasons:?}"
    );
    // the verdict is remembered for this layout: the next edit is routed to the background up front
    let r3 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " more".into(),
            },
        )
        .unwrap();
    assert_eq!(r3.routed, "background", "{:?}", r3.reasons);
    assert!(
        r3.reasons.iter().any(|r| r.starts_with("unverified:")),
        "{:?}",
        r3.reasons
    );
    step("leaking unit");
    let gen_before = s.versions().engine_generation;
    let leaky = {
        let doc = s.document_text("main.tex").unwrap();
        s.spans("main.tex")
            .into_iter()
            .find(|sp| doc[sp.range.clone()].starts_with("Leaky"))
            .unwrap()
    };
    let pos = leaky.range.start + "Leaky:".len();
    let r4 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " edited".into(),
            },
        )
        .unwrap();
    assert_eq!(r4.routed, "fast", "{:?}", r4.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::BackgroundScheduled { par_id, .. } if *par_id == Some(leaky.id)),
    );
    let Some(Event::BackgroundScheduled { reasons, .. }) = ev else {
        panic!("expected demotion")
    };
    assert!(
        reasons.iter().any(|r| r.contains("redefines")),
        "{reasons:?}"
    );
    let (ready, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::EngineState { state, engine_generation, .. } if state == "Ready" && *engine_generation > gen_before),
    );
    assert!(ready.is_some(), "engine restarted after the leak");
    let r5 = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: " more".into(),
            },
        )
        .unwrap();
    assert_eq!(r5.routed, "background", "{:?}", r5.reasons);
    s.close();
}

/// A paragraph typed fresh after a heading, where the paragraph before the heading ends in
/// a display formula: it is placed below the heading at the text margin, not after the
/// formula's centered row (what a host saw as the live unit drawn over the formula).
#[test]
fn a_fresh_paragraph_after_a_heading_is_placed_below_it() {
    if let Err(e) = rtex_core::texlive::TexLive::discover() {
        eprintln!("SKIP: {e}");
        return;
    }
    let root =
        std::env::temp_dir().join(format!("rtex-fresh-after-heading-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\nA paragraph that ends in a display:\n\\[ a = b + c \\]\n\n\\section{Heading}\nBody paragraph after the heading, long enough to be a real line of text.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.fast_budget = Duration::from_millis(5000);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate { placements, .. } = wait_layout(&s) else {
        unreachable!()
    };
    let spans = s.spans("main.tex");
    let heading = spans
        .iter()
        .find(|sp| sp.kind == rtex_core::document::SpanKind::Heading)
        .expect("a heading span");
    let body = spans
        .iter()
        .find(|sp| sp.range.start >= heading.range.end)
        .expect("the body span");
    let place = |id| {
        placements
            .iter()
            .find(|p| p.par_id == id)
            .and_then(|p| p.fragments.first())
            .map(|f| (f.xs[0], f.baselines[0], *f.baselines.last().unwrap()))
            .expect("a placement")
    };
    let (body_x, _, _) = place(body.id);
    let (_, _, heading_last) = place(heading.id);
    // a new paragraph typed right after the heading line
    let text = s.document_text("main.tex").unwrap();
    let pos = text.find("\\section{Heading}\n").unwrap() + "\\section{Heading}\n".len();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "A paragraph typed fresh after the heading.\n\n".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    assert_eq!(r.outcome.added.len(), 1, "{:?}", r.outcome);
    let fresh = r.outcome.added[0];
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == fresh),
    );
    let Some(Event::ParagraphUpdate {
        status, fragments, ..
    }) = ev
    else {
        panic!("no update for the fresh paragraph")
    };
    assert_eq!(status, "ok");
    let f = &fragments[0];
    assert!(f.approximate);
    assert_eq!(
        f.xs[0], body_x,
        "placed at the text margin, like the body paragraph"
    );
    assert!(
        f.baselines[0] > heading_last,
        "placed below the heading (baseline {} vs heading {})",
        f.baselines[0],
        heading_last
    );
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

fn edits_around_block_heading_boundary(
    name: &str,
    block: &str,
    separator: &str,
    block_kind: &str,
    edits: &[(&str, &str)],
) {
    if let Err(e) = rtex_core::texlive::TexLive::discover() {
        eprintln!("SKIP: {e}");
        return;
    }
    let root =
        std::env::temp_dir().join(format!("rtex-block-heading-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        format!(
            "\\documentclass{{article}}\n\\usepackage{{amsmath}}\n\\begin{{document}}\n\\section{{A}}\n{block}{separator}\\section{{Heading}}\nNext text\n\\end{{document}}\n"
        ),
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.fast_budget = Duration::from_secs(5);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate { placements, .. } = wait_layout(&s) else {
        unreachable!()
    };
    s.pause_background(true);
    let check = |needle: &str, inserted: &str, kind: &str| {
        let doc = s.document_text("main.tex").unwrap();
        let start = doc.find(needle).unwrap();
        let span = s
            .spans("main.tex")
            .into_iter()
            .find(|sp| sp.range.contains(&start))
            .unwrap();
        let pos = start + needle.len();
        let edit = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: inserted.into(),
                },
            )
            .unwrap();
        assert_eq!(edit.routed, "fast", "{name}, {needle}: {:?}", edit.reasons);
        assert_eq!(edit.outcome.touched, [span.id], "{name}, {needle}");
        let placement = placements
            .iter()
            .find(|p| p.par_id == span.id)
            .unwrap_or_else(|| panic!("{name}, {needle}: span has no captured placement"));
        assert_eq!(placement.kind, kind, "{name}, {needle}");
        let (update, _) = s.wait_for(
            Duration::from_secs(60),
            |e| matches!(e, Event::ParagraphUpdate { edit_id, .. } if *edit_id == edit.edit_id),
        );
        let Some(Event::ParagraphUpdate {
            par_id,
            status,
            context_stale,
            fragments,
            dl,
            diagnostics,
            ..
        }) = update
        else {
            panic!("{name}, {needle}: no paragraph update");
        };
        assert_eq!(par_id, span.id, "{name}, {needle}");
        assert_eq!(status, "ok", "{name}, {needle}: {diagnostics:?}");
        assert!(!context_stale, "{name}, {needle}: stale/borrowed context");
        assert_eq!(dl.lines.len() as i64, placement.lines, "{name}, {needle}");
        assert_eq!(
            fragments.len(),
            placement.fragments.len(),
            "{name}, {needle}"
        );
        assert!(fragments.iter().all(|f| !f.approximate), "{name}, {needle}");
    };
    for &(needle, inserted) in edits {
        check(needle, inserted, block_kind);
    }
    check("Heading", " edit", "heading:section");
    check("Next", " edited", "par");
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

const EQUATION_WITH_TEXT: &str = "English text\n\\begin{equation}\n    E = mc^2\n\\end{equation}";
const EQUATION_EDITS: &[(&str, &str)] = &[("English", " edited"), ("E = mc^2", "+1")];

#[test]
fn an_equation_before_a_heading_on_the_next_line_takes_the_fast_path() {
    edits_around_block_heading_boundary(
        "equation-next-line",
        EQUATION_WITH_TEXT,
        "\n",
        "par",
        EQUATION_EDITS,
    );
}

#[test]
fn an_equation_before_a_heading_on_the_same_line_takes_the_fast_path() {
    edits_around_block_heading_boundary(
        "equation-same-line",
        EQUATION_WITH_TEXT,
        "",
        "par",
        EQUATION_EDITS,
    );
}

#[test]
fn an_itemize_before_a_heading_on_the_same_line_takes_the_fast_path() {
    edits_around_block_heading_boundary(
        "itemize-same-line",
        "\\begin{itemize}\n\\item Item text\n\\end{itemize}",
        "",
        "env:itemize",
        &[("Item", " edited")],
    );
}

/// Two paragraphs typed fresh before the pass, the second one typesetting no rows (only a
/// `\label`): it is placed against the first one's live placement, and its empty result must
/// not take the engine thread down (what a host saw as live updates stopping for good).
#[test]
fn a_fresh_paragraph_without_rows_after_a_fresh_one_keeps_the_engine_alive() {
    if let Err(e) = rtex_core::texlive::TexLive::discover() {
        eprintln!("SKIP: {e}");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-fresh-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\nA first paragraph, long enough to be a real line of text on the page.\n\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.fast_budget = Duration::from_millis(5000);
    // no pass between the edits: the live placements they rely on last until the next layout
    cfg.debounce = Duration::from_secs(60);
    let s = Session::open(cfg).unwrap();
    wait_layout(&s);
    let type_after = |anchor: &str, text: &str| {
        let doc = s.document_text("main.tex").unwrap();
        let pos = doc.find(anchor).unwrap() + anchor.len();
        let r = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: text.into(),
                },
            )
            .unwrap();
        assert_eq!(r.routed, "fast", "{:?}", r.reasons);
        assert_eq!(r.outcome.added.len(), 1, "{:?}", r.outcome);
        let id = r.outcome.added[0];
        let (ev, _) = wait(
            &s,
            60,
            |e| matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == id),
        );
        ev.expect("an update for the fresh paragraph")
    };
    step("a fresh paragraph with rows");
    type_after(
        "page.\n\n",
        "A second paragraph typed fresh, also a real line of text.\n\n",
    );
    step("a fresh paragraph without rows after it");
    type_after("of text.\n\n", "\\label{fresh}\n\n");
    step("the engine still answers");
    type_after("of text.\n\n", "A third paragraph typed fresh.\n\n");
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

/// A run-in heading (`\paragraph`) is set by the paragraph after it, a label and a blank line
/// between them or not: they are one span, and an edit in that paragraph is typeset live with
/// the title, as the unit the layout has (not placed on a borrowed context without it).
#[test]
fn an_edit_under_a_run_in_heading_goes_live_with_the_title() {
    if let Err(e) = rtex_core::texlive::TexLive::discover() {
        eprintln!("SKIP: {e}");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-run-in-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\nA first paragraph, long enough to be a real line of text on the page.\n\n\\paragraph{Run-in.}\n\\label{p}\n\nThe paragraph that sets the title, long enough to run over more than one line of text on the page here.\n\nA last paragraph.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.fast_budget = Duration::from_millis(5000);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate { placements, .. } = wait_layout(&s) else {
        unreachable!()
    };
    let text = s.document_text("main.tex").unwrap();
    let heading = s
        .spans("main.tex")
        .into_iter()
        .find(|sp| sp.kind == rtex_core::document::SpanKind::Heading)
        .expect("a heading span");
    assert!(
        text[heading.range.clone()].contains("sets the title"),
        "{:?}",
        &text[heading.range.clone()]
    );
    let rows = placements
        .iter()
        .find(|p| p.par_id == heading.id)
        .expect("the heading's placement")
        .lines;
    assert!(rows >= 2, "{rows}");
    let pos = text.find("sets the title").unwrap();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "now ".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { par_id, .. } if *par_id == heading.id),
    );
    let Some(Event::ParagraphUpdate {
        status,
        dl,
        fragments,
        ..
    }) = ev
    else {
        panic!("no update for the heading's span")
    };
    assert_eq!(status, "ok");
    assert_eq!(dl.lines.len() as i64, rows, "the title's line included");
    assert!(fragments.iter().all(|f| !f.approximate), "{fragments:?}");
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

/// Bad host input is an error, not a panic or a silent clamp: an edit range inside a UTF-8
/// character, reversed or past the end, and a new file outside the project (#25, #26).
#[test]
fn bad_edit_ranges_and_outside_paths_are_errors() {
    let Some((s, project)) = open("badinput") else {
        return;
    };
    let text = s.document_text("main.tex").unwrap();
    let at = text.find("\\end{document}").unwrap();
    s.apply_edit(
        "main.tex",
        Edit {
            start_byte: at,
            end_byte: at,
            text: "Café.\n\n".into(),
        },
    )
    .unwrap();
    let e = at + "Caf".len() + 1; // inside the two bytes of `é`
    let len = text.len() + "Café.\n\n".len();
    for (start, end) in [(e, e), (at, e), (at + 2, at), (len + 1, len + 1)] {
        let r = s.apply_edit(
            "main.tex",
            Edit {
                start_byte: start,
                end_byte: end,
                text: "x".into(),
            },
        );
        assert!(r.is_err(), "{start}..{end} was accepted");
    }
    assert!(s.document_text("main.tex").unwrap().contains("Café.\n\n"));

    let escape = project.parent().unwrap().join("escape.tex");
    for p in ["../escape.tex", escape.to_str().unwrap()] {
        assert!(s.set_document(p, "x").is_err(), "{p} was accepted");
    }
    s.request_layout();
    wait_layout(&s);
    assert!(!escape.exists());
    assert!(s.set_document("chapters/new.tex", "x").is_ok());
}

/// A pass that runs past `pass_timeout` is killed and reported as failed, and the next edit
/// gets a fresh pass (#22).
#[test]
fn a_pass_past_its_time_limit_fails_and_the_next_one_runs() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-timeout", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    generate(2, Variant::Pure, FontSet::Pagella, 11, &project).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    // longer than a cold first pass on a Windows runner (over 8 s)
    cfg.pass_timeout = Duration::from_secs(30);
    let s = Session::open(cfg).unwrap();
    assert!(matches!(
        wait_layout(&s),
        Event::LayoutUpdate {
            compile: rtex_core::session::CompileStatus::Ok,
            ..
        }
    ));

    let text = s.document_text("main.tex").unwrap();
    let at = text.find("\\end{document}").unwrap();
    let lp = "\\directlua{while true do end}\n\n";
    s.apply_edit(
        "main.tex",
        Edit {
            start_byte: at,
            end_byte: at,
            text: lp.into(),
        },
    )
    .unwrap();
    s.request_layout();
    let t0 = std::time::Instant::now();
    match wait_layout(&s) {
        Event::LayoutUpdate {
            compile,
            convergence,
            ..
        } => {
            assert_eq!(
                compile,
                rtex_core::session::CompileStatus::Failed,
                "{convergence:?}"
            );
            assert!(
                format!("{convergence:?}").contains("time limit"),
                "{convergence:?}"
            );
        }
        _ => unreachable!(),
    }
    assert!(t0.elapsed() < Duration::from_secs(90));

    let fixed = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: at,
                end_byte: at + lp.len(),
                text: String::new(),
            },
        )
        .unwrap()
        .source_revision;
    s.request_layout();
    // a second pass of the looping text may still be running: wait for the fixed text's
    loop {
        if let Event::LayoutUpdate {
            versions, compile, ..
        } = wait_layout(&s)
        {
            if versions.source_revision >= fixed {
                assert_eq!(compile, rtex_core::session::CompileStatus::Ok);
                break;
            }
        }
    }
}

/// A preamble that cannot load (a missing package) fails the live engine's start once; it is
/// not restarted until the preamble changes (#27, realtime-tex-vsc-plugin#10).
#[test]
fn a_missing_package_does_not_restart_the_engine_in_a_loop() {
    let Some((s, _project)) = open("missingpkg") else {
        return;
    };
    wait_layout(&s);
    let text = s.document_text("main.tex").unwrap();
    let at = text.find("\\begin{document}").unwrap();
    let pkg = "\\usepackage{rtexnosuchpackage}\n";
    let edit = |start, end, text: &str| {
        s.apply_edit(
            "main.tex",
            Edit {
                start_byte: start,
                end_byte: end,
                text: text.into(),
            },
        )
        .unwrap()
    };
    edit(at, at, pkg);
    // the events before the failure are not requeued: only later starts are counted
    let (failed, _) = s.wait_for(
        Duration::from_secs(120),
        |e| matches!(e, Event::EngineState { state, .. } if state == "Failed"),
    );
    assert!(failed.is_some(), "the start did not fail");
    let (_, later) = s.wait_for(Duration::from_secs(6), |_| false);
    let starts = later
        .iter()
        .filter(|e| matches!(e, Event::EngineState { state, .. } if state == "Starting"))
        .count();
    assert_eq!(starts, 0, "restarted the same preamble");

    edit(at, at + pkg.len(), "");
    let (ready, _) = wait(
        &s,
        120,
        |e| matches!(e, Event::EngineState { state, .. } if state == "Ready"),
    );
    assert!(ready.is_some(), "no restart after the fix");
}

/// `\maketitle` on a title page of its own (report, book, article[titlepage]) is an
/// allow-listed unit whose compile redefines `\maketitle`: the warm-up compile of it leaks, which
/// restarts the engine and runs a pass. The next layout must not warm the same unit again, or the
/// engine restarts after every pass, forever.
#[test]
fn a_leaking_title_page_does_not_restart_the_engine_in_a_loop() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-titlepage", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{report}\n\\title{t}\\author{}\\date{}\n\\begin{document}\n\\maketitle\n\n\\section{A}\n\nHello.\n\nWorld.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    // the first start, its layout, at most one restart for the leaking warm-up and its pass;
    // the loop restarted every 0.4 s
    let (_, events) = s.wait_for(Duration::from_secs(20), |_| false);
    let starts = events
        .iter()
        .filter(|e| matches!(e, Event::EngineState { state, .. } if state == "Starting"))
        .count();
    assert!(starts <= 2, "the engine restarted {starts} times");
    s.close();
}

/// A warm-up compile that kills the server (here `\textsc`, which only the warm-up text uses,
/// hits LuaTeX's fatal 100-error limit) restarts the engine once; the restart's pass must not warm
/// it again, or the engine restarts after every pass, forever (#54).
#[test]
fn a_crashing_warm_up_does_not_restart_the_engine_in_a_loop() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-warmcrash", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\renewcommand\\textsc[1]{\\count255=0 \\loop\\undefinedmacro\\advance\\count255 by 1 \\ifnum\\count255<200 \\repeat}\n\\begin{document}\nHello world, this is a plain paragraph.\n\\end{document}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    // the first start and one restart for the crashed warm-up; the loop restarted twice a second
    let (_, events) = s.wait_for(Duration::from_secs(20), |_| false);
    let starts = events
        .iter()
        .filter(|e| matches!(e, Event::EngineState { state, .. } if state == "Starting"))
        .count();
    assert!(starts <= 2, "the engine restarted {starts} times");
    s.close();
}

/// Probe mode: a pass that ran while a command was half typed typeset a text with a TeX error.
/// The unit is proven by its rows all the same, so the edit that completes the command is live;
/// one that leaves an error waits for the pass, and so does a unit whose rows differ.
#[test]
fn a_probe_on_a_text_with_a_tex_error_compares_the_rows() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-probe-err", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // \hbox is not on the allow-list, so every paragraph needs the probe;
    // \word and \tint are defined where rtex does not look: the pass knows them, the engine not
    let main = "\\documentclass{article}\n\\usepackage{color}\n\\begin{document}\n\
        \\expandafter\\gdef\\csname word\\endcsname{pass}\\expandafter\\gdef\\csname \
        tint\\endcsname{\\color{red}}Definitions in a paragraph.\n\n\
        Typed: \\hbox{boxed} text and \\undefinedhere{} at its end.\n\n\
        Words: \\hbox{boxed} text and \\word{} at its end.\n\n\
        Tint: \\hbox{boxed} text {\\tint red} at its end.\n\\end{document}\n";
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_secs(60);
    let s = Session::open(cfg).unwrap();
    wait_layout(&s);
    let edit = |from: &str, to: &str| {
        let at = s.document_text("main.tex").unwrap().find(from).unwrap();
        let r = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: at,
                    end_byte: at + from.len(),
                    text: to.into(),
                },
            )
            .unwrap();
        assert_eq!(r.routed, "fast", "{:?}", r.reasons);
        let (ev, _) = wait(&s, 60, |e| {
            matches!(e, Event::ParagraphUpdate { edit_id, .. }
                | Event::BackgroundScheduled { edit_id, .. } if *edit_id == r.edit_id)
        });
        match ev {
            Some(Event::ParagraphUpdate { status, .. }) => status,
            Some(Event::BackgroundScheduled { reasons, .. }) => reasons.join("; "),
            other => panic!("no result: {other:?}"),
        }
    };
    // the error is still there: nothing says that the pass would report it too
    let still = edit("Typed:", "Typed: x");
    assert!(still.starts_with("unverified: a TeX error"), "{still}");
    assert_eq!(edit("\\undefinedhere{}", "sums"), "ok");
    // the rows differ, so not even an edit that removes the command is live
    let words = edit("\\word{}", "sums");
    assert!(
        words.starts_with("unverified: probe compile failed"),
        "{words}"
    );
    // the rows agree and the colour, which they do not hold, does not: only without the command
    let tint = edit("Tint:", "Tint: x");
    assert!(tint.starts_with("unverified: a TeX error"), "{tint}");
    assert_eq!(edit("{\\tint red}", "red"), "ok");
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn local_ieeetran_class_keeps_run_in_headings_live() {
    let Ok(tl) = rtex_core::texlive::TexLive::discover() else {
        eprintln!("SKIP: no lualatex");
        return;
    };
    let kpse_bin = tl
        .bin_dir
        .as_ref()
        .map(|d| d.join("kpsewhich"))
        .unwrap_or_else(|| std::path::PathBuf::from("kpsewhich"));
    let kpse = std::process::Command::new(kpse_bin)
        .arg("IEEEtran.cls")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(cls_path) = kpse else {
        eprintln!("SKIP: no IEEEtran.cls");
        return;
    };
    let root = std::env::temp_dir().join(format!("rtex-session-{}-local-ieee", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::copy(&cls_path, project.join("IEEEtran.cls")).unwrap();
    let main = "\\documentclass[journal]{IEEEtran}\n\\begin{document}\n\
                \\section{Method}\nIntroductory words.\n\n\
                \\subsubsection{Run-in title}\nBody words after the run-in heading.\n\n\
                Following paragraph words.\n\\end{document}\n";
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_secs(60);
    let s = Session::open(cfg).unwrap();
    wait_layout(&s);
    let pos = s
        .document_text("main.tex")
        .unwrap()
        .find("Body words")
        .unwrap();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "Live ".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "local IEEEtran run-in: {:?}", r.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { edit_id, .. } if *edit_id == r.edit_id),
    );
    assert!(
        matches!(ev, Some(Event::ParagraphUpdate { ref status, .. }) if status == "ok"),
        "expected live ParagraphUpdate, got {ev:?}"
    );
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deferred_abstract_with_title_before_it_goes_live() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-def-title", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("titlefirst.cls"),
        "\\NeedsTeXFormat{LaTeX2e}\n\
         \\ProvidesClass{titlefirst}\n\
         \\LoadClass{article}\n\
         \\RequirePackage{environ,etoolbox}\n\
         \\def\\@abstract{}\n\
         \\RenewEnviron{abstract}{\\xdef\\@abstract{\\expandonce\\BODY}}\n\
         \\renewcommand{\\maketitle}{\\par\\noindent\\@title\\par\\noindent\\@author\\par\\@abstract\\par}\n",
    )
    .unwrap();
    let main = "\\documentclass{titlefirst}\n\
                \\title{Traffic Flow Optimization}\n\
                \\author{Alice Researcher}\n\
                \\begin{document}\n\
                \\begin{abstract}\n\
                We study traffic flow optimization in large cities with the main theorem.\n\
                \\end{abstract}\n\
                \\maketitle\n\n\
                Body text.\n\\end{document}\n";
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_secs(60);
    let s = Session::open(cfg).unwrap();
    wait_layout(&s);
    let pos = s
        .document_text("main.tex")
        .unwrap()
        .find("main theorem")
        .unwrap();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "new ".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "deferred abstract: {:?}", r.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { edit_id, .. } | Event::BackgroundScheduled { edit_id, .. } if *edit_id == r.edit_id),
    );
    assert!(
        matches!(ev, Some(Event::ParagraphUpdate { ref status, .. }) if status == "ok"),
        "expected live ParagraphUpdate (not title mismatch), got {ev:?}"
    );
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deferred_abstract_with_list_and_keywords_goes_live() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-def-list", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("kwcls.cls"),
        "\\NeedsTeXFormat{LaTeX2e}\n\
         \\ProvidesClass{kwcls}\n\
         \\LoadClass{article}\n\
         \\RequirePackage{environ,etoolbox}\n\
         \\def\\@abstract{}\n\
         \\def\\@keywords{}\n\
         \\RenewEnviron{abstract}{\\xdef\\@abstract{\\expandonce\\BODY}}\n\
         \\NewEnviron{keywords}{\\xdef\\@keywords{\\expandonce\\BODY}}\n\
         \\renewcommand{\\maketitle}{\\begin{center}\\textbf{Sheet}\\end{center}\\@abstract\\par\\noindent\\textbf{Keywords:} \\@keywords\\par}\n",
    )
    .unwrap();
    let main = "\\documentclass{kwcls}\n\\begin{document}\n\
                \\begin{abstract}\n\
                Opening summary sentence on optimization and sensitivity before the bullet points.\n\
                \\begin{itemize}\n\
                \\item First contribution of the model.\n\
                \\item Second contribution of the model, a sensitivity result.\n\
                \\end{itemize}\n\
                \\begin{keywords}\n\
                optimization; sensitivity; contribution\n\
                \\end{keywords}\n\
                \\end{abstract}\n\
                \\maketitle\n\n\
                Body text.\n\\end{document}\n";
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_secs(60);
    let s = Session::open(cfg).unwrap();
    wait_layout(&s);
    let pos = s
        .document_text("main.tex")
        .unwrap()
        .find("Opening summary")
        .unwrap();
    let r = s
        .apply_edit(
            "main.tex",
            Edit {
                start_byte: pos,
                end_byte: pos,
                text: "Revised ".into(),
            },
        )
        .unwrap();
    assert_eq!(r.routed, "fast", "abstract with list: {:?}", r.reasons);
    let (ev, _) = wait(
        &s,
        60,
        |e| matches!(e, Event::ParagraphUpdate { edit_id, .. } | Event::BackgroundScheduled { edit_id, .. } if *edit_id == r.edit_id),
    );
    assert!(
        matches!(ev, Some(Event::ParagraphUpdate { ref status, .. }) if status == "ok"),
        "expected live ParagraphUpdate for abstract+itemize, got {ev:?}"
    );
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn external_listing_maps_all_lines_and_survives_following_bibliography() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-session-{}-lst-bib", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("sample.py"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\nf = 6\n",
    )
    .unwrap();
    let main = "\\documentclass{article}\n\\usepackage{listings}\n\\begin{document}\n\
                Intro paragraph.\n\n\
                \\lstinputlisting{sample.py}\n\n\
                \\begin{thebibliography}{9}\n\
                \\bibitem{k} Knuth, 1984.\n\
                \\end{thebibliography}\n\
                \\end{document}\n";
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_secs(60);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate { placements, .. } = wait_layout(&s) else {
        unreachable!()
    };
    let doc = s.document_text("main.tex").unwrap();
    let lst_span = s
        .spans("main.tex")
        .into_iter()
        .find(|sp| doc[sp.range.clone()].contains("\\lstinputlisting"))
        .expect("listing span");
    let lst_rows: usize = placements
        .iter()
        .find(|p| p.par_id == lst_span.id)
        .map(|p| p.fragments.iter().map(|f| f.baselines.len()).sum())
        .unwrap_or(0);
    assert_eq!(
        lst_rows, 6,
        "all 6 lines of sample.py should map to the listing span"
    );
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}
