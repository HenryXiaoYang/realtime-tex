//! Convergence contract: converged layouts equal a clean instrumented run of the final source,
//! the capture package leaves the PDF unchanged, bibliographies converge, degraded pages carry a
//! PDF fallback. Skipped without lualatex.

mod common;

use rtex_core::background::{run_pass, BibTool};
use rtex_core::capture::run_capture;
use rtex_core::fixtures::{generate, FontSet, Variant};
use rtex_core::session::CompileStatus;
use rtex_core::texlive::TexLive;
use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::path::Path;
use std::time::Duration;

fn setup(
    name: &str,
    pages: u32,
    variant: Variant,
) -> Option<(TexLive, std::path::PathBuf, std::path::PathBuf)> {
    let tl = match TexLive::discover() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("SKIP: {e}");
            return None;
        }
    };
    let root = std::env::temp_dir().join(format!("rtex-conv-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    generate(pages, variant, FontSet::Pagella, 5, &project).unwrap();
    Some((tl, root, project))
}

/// The next layout that ends a run: a slow multi-pass run also delivers each finished pass
/// as a provisional layout (`Converging { reasons: ["another pass is running"] }`), skipped here.
fn wait_layout(s: &Session, secs: u64) -> Event {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let (ev, _) = s.wait_for(left, |e| matches!(e, Event::LayoutUpdate { .. }));
        let ev = ev.expect("layout update");
        if let Event::LayoutUpdate {
            convergence: rtex_core::Convergence::Converging { reasons, .. },
            ..
        } = &ev
        {
            if reasons.iter().any(|r| r == "another pass is running") {
                continue;
            }
        }
        return ev;
    }
}

/// The session's last layout equals a fresh instrumented run of its text: page display lists,
/// placements and PDF.
fn assert_layout_equals_fresh_run(tl: &TexLive, s: &Session, root: &Path) {
    // fresh instrumented run of the final text in a separate directory
    let final_text = s.document_text("main.tex").unwrap();
    let fresh_src = root.join("fresh-src");
    std::fs::create_dir_all(&fresh_src).unwrap();
    std::fs::write(fresh_src.join("main.tex"), &final_text).unwrap();
    let fresh = run_pass(
        tl,
        &fresh_src,
        "main.tex",
        &root.join("fresh-out"),
        5,
        BibTool::Auto,
        true,
    )
    .unwrap();
    assert!(fresh.aux_stable);
    // compare page display lists and per-paragraph placements with the session's layout
    // passes run in build/bg/pass-0 and pass-1 alternately: the last one holds the layout
    let session_out = [0, 1]
        .iter()
        .map(|n| root.join("build").join("bg").join(format!("pass-{n}")))
        .filter(|d| d.join("main.rtex.json").exists())
        .max_by_key(|d| {
            std::fs::metadata(d.join("main.rtex.json"))
                .and_then(|m| m.modified())
                .ok()
        })
        .expect("a pass directory");
    for n in 1..=fresh.capture.json.pages {
        let a = std::fs::read(session_out.join(format!("main.rtex-page{n}.bin"))).unwrap();
        let b = std::fs::read(
            root.join("fresh-out")
                .join(format!("main.rtex-page{n}.bin")),
        )
        .unwrap();
        assert_eq!(
            a, b,
            "page {n} display list differs between converged session layout and fresh run"
        );
    }
    // the paragraphs of the table of contents come from the .toc of the pass directory; on Windows
    // TeX may write its drive letter in the other case
    let paragraphs = |dir: &Path| {
        let json = std::fs::read_to_string(dir.join("main.rtex.json")).unwrap();
        let dir = rtex_core::paths::tex(&rtex_core::paths::canonical(dir).unwrap());
        serde_json::from_str::<serde_json::Value>(&json.replace(&dir[1..], "")).unwrap()
            ["paragraphs"]
            .take()
    };
    assert_eq!(
        paragraphs(&session_out),
        paragraphs(&root.join("fresh-out"))
    );
    // and the PDFs are equal (instrumented vs instrumented, different runs)
    let d = rtex_verify_compare(
        &session_out.join("main.pdf"),
        &root.join("fresh-out").join("main.pdf"),
    );
    assert!(d, "PDFs differ");
}

#[test]
fn converged_layout_equals_fresh_instrumented_run() {
    let Some((tl, root, project)) = setup("t2", 2, Variant::Pure) else {
        return;
    };
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let s = Session::open(cfg).unwrap();
    let Event::LayoutUpdate {
        eligible_paragraphs,
        ..
    } = wait_layout(&s, 120)
    else {
        unreachable!()
    };
    // edits: one fast-path paragraph, one label/ref pair (needs two passes), one new paragraph
    let doc = s.document_text("main.tex").unwrap();
    let spans = s.spans("main.tex");
    let body = spans
        .iter()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let p1 = body.range.start + doc[body.range.clone()].find(' ').unwrap();
    s.apply_edit(
        "main.tex",
        Edit {
            start_byte: p1,
            end_byte: p1,
            text: " inserted words that lengthen the paragraph by a line or so, hopefully".into(),
        },
    )
    .unwrap();
    let doc = s.document_text("main.tex").unwrap();
    let last_body = spans
        .iter()
        .rev()
        .find(|sp| eligible_paragraphs.contains(&sp.id))
        .unwrap();
    let p2 = doc[..last_body.range.end].rfind('.').unwrap() + 1;
    s.apply_edit(
        "main.tex",
        Edit {
            start_byte: p2,
            end_byte: p2,
            text: "\\label{sec:x} As seen on page~\\pageref{sec:x}.\n\nA brand new paragraph."
                .into(),
        },
    )
    .unwrap();
    // wait until converged on the latest revision
    let mut converged = None;
    for _ in 0..6 {
        let Event::LayoutUpdate {
            versions,
            convergence,
            compile,
            ..
        } = wait_layout(&s, 180)
        else {
            unreachable!()
        };
        assert_eq!(compile, CompileStatus::Ok);
        if convergence == Convergence::Converged
            && versions.source_revision == s.versions().source_revision
        {
            converged = Some(versions);
            break;
        }
    }
    let versions = converged.expect("converged");
    assert!(versions.layout_version >= 2);
    assert_layout_equals_fresh_run(&tl, &s, &root);
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_an_edit_overtakes_ends_early_and_references_settle_afterwards() {
    let Ok(tl) = TexLive::discover() else {
        eprintln!("SKIP: no lualatex");
        return;
    };
    let root = std::env::temp_dir().join(format!("rtex-overtaken-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // every pass waits in the body while the gate is shut
    let gate = root.join("gate-open");
    let main = format!(
        "\\documentclass{{article}}\n\\pdfvariable suppressoptionalinfo 1023\n\
         \\begin{{document}}\n\\directlua{{while not io.open([[{}]]) do os.sleep(0.02) end}}\n\
         \\tableofcontents\n\nSee section~\\ref{{last}} on page~\\pageref{{last}}.\n\n\
         \\newpage\n\\section{{Last}}\\label{{last}}\n\nThe last paragraph.\n\\end{{document}}\n",
        rtex_core::paths::tex(&gate)
    );
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    // time to shut the gate again before the next run
    cfg.debounce = Duration::from_secs(1);
    let bg = cfg.build_dir.join("bg");
    let s = Session::open(cfg).unwrap();
    let add_section = |n: u32| {
        let at = s
            .document_text("main.tex")
            .unwrap()
            .find("\\newpage")
            .unwrap();
        let text = format!("\\newpage\n\\section{{Added {n}}}\n\n");
        s.apply_edit(
            "main.tex",
            Edit {
                start_byte: at,
                end_byte: at,
                text,
            },
        )
        .unwrap();
    };
    let wait_pass_in = |dir: &str| {
        let t0 = std::time::Instant::now();
        while !bg.join(dir).join("main.aux").exists() {
            assert!(t0.elapsed() < Duration::from_secs(120), "no pass in {dir}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // the first run (three passes when left alone) is overtaken in its first pass
    wait_pass_in("pass-0");
    add_section(1);
    std::fs::write(&gate, "").unwrap();
    let Event::LayoutUpdate {
        convergence,
        passes,
        ..
    } = wait_layout(&s, 180)
    else {
        unreachable!()
    };
    assert!(
        matches!(convergence, Convergence::Stale { .. }),
        "{convergence:?}"
    );
    assert_eq!(passes, 1);
    // its references are not settled: the next session must not start from it
    std::fs::remove_file(&gate).unwrap();
    wait_pass_in("pass-1");
    assert!(
        rtex_core::restore::current_dir(&bg.join("restore")).is_none(),
        "saved a layout whose references are not settled"
    );
    std::fs::write(&gate, "").unwrap();
    let Event::LayoutUpdate { pages_total, .. } = wait_layout(&s, 180) else {
        unreachable!()
    };
    assert_eq!(pages_total, 3, "another pass on the text before the edit");
    // an edit during each of the next runs, then none
    for n in 2..5 {
        add_section(n);
        std::thread::sleep(Duration::from_millis(1300));
    }
    loop {
        let Event::LayoutUpdate {
            versions,
            convergence,
            ..
        } = wait_layout(&s, 180)
        else {
            unreachable!()
        };
        match convergence {
            // a pass can fit between two of the edits
            Convergence::Converged if versions.source_revision == s.versions().source_revision => {
                break
            }
            Convergence::Converged | Convergence::Stale { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert_layout_equals_fresh_run(&tl, &s, &root);
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

fn rtex_verify_compare(a: &std::path::Path, b: &std::path::Path) -> bool {
    // byte-level comparison is enough here: fixtures suppress all optional PDF info
    std::fs::read(a).unwrap() == std::fs::read(b).unwrap()
}

#[test]
fn capture_package_does_not_change_output() {
    let Some((tl, root, project)) = setup("t3", 2, Variant::Mixed) else {
        return;
    };
    let main = std::fs::read_to_string(project.join("main.tex")).unwrap();
    let main = common::compressed_as_preview(&main);
    std::fs::write(project.join("main.tex"), main).unwrap();
    let inst = run_pass(
        &tl,
        &project,
        "main.tex",
        &root.join("inst"),
        5,
        BibTool::Auto,
        true,
    )
    .unwrap();
    let clean = run_pass(
        &tl,
        &project,
        "main.tex",
        &root.join("clean"),
        5,
        BibTool::Auto,
        false,
    )
    .unwrap();
    assert!(inst.aux_stable && clean.aux_stable);
    assert!(inst.bib_ran, "mixed fixture cites, biber must run");
    assert!(
        rtex_verify_compare(&inst.capture.pdf, &clean.capture.pdf),
        "instrumented and clean PDFs differ"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// LuaTeX compresses some PNGs again, slowly at the default level: a preview is not worth it.
#[test]
fn only_previews_are_compressed_fast() {
    let Some((tl, root, _)) = setup("compression", 1, Variant::Pure) else {
        return;
    };
    let level = |setting: &str, instrumented| {
        let main = format!(
            "\\documentclass{{article}}\n{setting}\n\\begin{{document}}\nText.\n\
             \\typeout{{level=\\the\\pdfvariable compresslevel.}}\n\\end{{document}}\n"
        );
        let project = root.join("compression");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("main.tex"), main).unwrap();
        let out = root.join("out");
        let run = run_capture(&tl, &project, "main.tex", &out, instrumented).unwrap();
        let log = std::fs::read_to_string(run.log).unwrap();
        let level = log.split_once("level=").unwrap().1;
        level.split_once('.').unwrap().0.to_string()
    };
    assert_eq!(level("", false), "9");
    assert_eq!(level("", true), "1");
    assert_eq!(level("\\pdfvariable compresslevel=0", true), "0");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mixed_document_converges_through_biber_and_degrades_literal_pages() {
    let Some((_tl, root, project)) = setup("mixed", 2, Variant::Mixed) else {
        return;
    };
    // add a paragraph with a raw PDF literal: the traversal cannot represent its drawing
    let main = project.join("main.tex");
    let text = std::fs::read_to_string(&main).unwrap();
    let text = text.replacen("\\end{document}", "A paragraph with a literal \\pdfextension literal{0 0 10 10 re f} drawing.\n\n\\end{document}", 1);
    std::fs::write(&main, text).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    let s = Session::open(cfg).unwrap();
    // provisional layouts (a pass took long on a loaded machine) deliver pages first; the final
    // one lists only the pages that changed since, so degraded pages are collected across all
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    let mut degraded: Vec<i64> = Vec::new();
    let (convergence, compile, passes, pdf_fallback) = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let (ev, _) = s.wait_for(left, |e| matches!(e, Event::LayoutUpdate { .. }));
        let Some(Event::LayoutUpdate {
            convergence,
            compile,
            passes,
            pages_changed,
            pdf_fallback,
            ..
        }) = ev
        else {
            panic!("layout update");
        };
        degraded.extend(pages_changed.iter().filter(|p| !p.exact).map(|p| p.page));
        let provisional = matches!(&convergence, Convergence::Converging { reasons, .. }
            if reasons.iter().any(|r| r == "another pass is running"));
        if !provisional {
            break (convergence, compile, passes, pdf_fallback);
        }
    };
    assert_eq!(compile, CompileStatus::Ok);
    assert_eq!(convergence, Convergence::Converged);
    assert!(
        passes >= 2,
        "citations need at least two passes, got {passes}"
    );
    assert!(!degraded.is_empty(), "the literal page must be degraded");
    assert!(
        pdf_fallback.as_ref().map(|p| p.exists()).unwrap_or(false),
        "degraded pages need a PDF fallback"
    );
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}
