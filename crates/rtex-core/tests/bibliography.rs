//! Bibliographies, indices and glossaries across passes and the live engine. Skipped without
//! lualatex.

use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn session(name: &str, files: &[(&str, &str)]) -> Option<(Session, PathBuf, PathBuf)> {
    session_with_main(name, "main.tex", files)
}

fn session_with_main(
    name: &str,
    main: &str,
    files: &[(&str, &str)],
) -> Option<(Session, PathBuf, PathBuf)> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-bib-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (rel, text) in files {
        let path = project.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let mut cfg = SessionConfig::new(&project, main);
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    cfg.fast_budget = Duration::from_millis(5000); // timing is not what these tests measure
    let build = cfg.build_dir.clone();
    Some((Session::open(cfg).unwrap(), project, build))
}

/// Wait for a layout that ends a run (provisional per-pass layouts skipped).
fn wait_converged(s: &Session) -> Event {
    let (ev, others) = s.wait_for(Duration::from_secs(180), |e| {
        matches!(
            e,
            Event::LayoutUpdate {
                convergence: Convergence::Converged | Convergence::PassLimitReached { .. },
                ..
            }
        )
    });
    for o in others {
        s.requeue(o);
    }
    ev.expect("no converged layout")
}

fn insert_after(s: &Session, project: &Path, needle: &str, text: &str) {
    let src = std::fs::read_to_string(project.join("main.tex")).unwrap();
    let at = src.find(needle).unwrap() + needle.len();
    s.apply_edit(
        "main.tex",
        Edit {
            start_byte: at,
            end_byte: at,
            text: text.into(),
        },
    )
    .unwrap();
}

const BIB: &str = "@book{knuth1984,author={Donald E. Knuth},title={The {\\TeX}book},\
                   publisher={Addison-Wesley},year={1984}}\n";

#[test]
fn biblatex_citations_are_live_in_a_session_opened_without_a_build() {
    // the server starts before any pass, so it has no .bbl: biblatex prints the bare key and
    // the probe would keep the citing paragraph on the pass for the whole session
    let main = "\\documentclass{article}\n\\usepackage[backend=bibtex]{biblatex}\n\
                \\addbibresource{refs.bib}\n\\begin{document}\n\
                First paragraph cites the book~\\cite{knuth1984} in running text.\n\n\
                A second paragraph without citations.\n\\printbibliography\n\\end{document}\n";
    let Some((s, project, _)) = session("biblatex", &[("main.tex", main), ("refs.bib", BIB)])
    else {
        return;
    };
    wait_converged(&s);
    // the server is replaced by one that read the layout's .bbl
    let (swap, others) = s.wait_for(Duration::from_secs(60), |e| {
        matches!(e, Event::EngineState { state, reason: Some(r), .. }
            if state == "Ready" && r.contains("bibliography"))
    });
    for o in others {
        s.requeue(o);
    }
    assert!(swap.is_some(), "no server with the new bibliography");
    insert_after(&s, &project, "in running text", " More words");
    let (ev, _) = s.wait_for(Duration::from_secs(30), |e| {
        matches!(
            e,
            Event::ParagraphUpdate { .. } | Event::BackgroundScheduled { .. }
        )
    });
    match ev {
        Some(Event::ParagraphUpdate { status, .. }) => assert_eq!(status, "ok"),
        other => panic!("the citing paragraph is not live: {other:?}"),
    }
}

#[test]
fn a_citation_the_database_lacks_does_not_cost_extra_passes() {
    // biblatex keeps asking for BibTeX while a key is unresolved (a citation being typed):
    // BibTeX has run and no further pass can change that
    let main = "\\documentclass{article}\n\\usepackage[backend=bibtex]{biblatex}\n\
                \\addbibresource{refs.bib}\n\\begin{document}\n\
                First paragraph cites a missing book~\\cite{knuth1986} in running text.\n\n\
                A second paragraph without citations.\n\\printbibliography\n\\end{document}\n";
    let Some((s, project, _)) = session("missing-key", &[("main.tex", main), ("refs.bib", BIB)])
    else {
        return;
    };
    let run = |s: &Session| match wait_converged(s) {
        Event::LayoutUpdate {
            convergence,
            passes,
            ..
        } => (convergence, passes),
        _ => unreachable!(),
    };
    let (convergence, passes) = run(&s);
    assert_eq!(convergence, Convergence::Converged);
    assert!(passes <= 3, "first layout took {passes} passes");
    insert_after(&s, &project, "A second paragraph", " with more words");
    s.request_layout();
    let (convergence, passes) = run(&s);
    assert_eq!(convergence, Convergence::Converged);
    assert_eq!(passes, 1, "a layout after an edit");
}

#[test]
fn an_entry_cited_only_by_another_entry_is_resolved() {
    let main = "\\documentclass{article}\n\\usepackage[backend=bibtex]{biblatex}\n\
                \\addbibresource{refs.bib}\n\\begin{document}\n\
                A paragraph that cites the first book~\\cite{first} only.\n\
                \\printbibliography\n\\end{document}\n";
    let bib =
        "@book{first,author={A. Author},title={First},year={1984},note={See \\cite{second}}}\n\
               @book{second,author={B. Author},title={Second},year={1986}}\n";
    let Some((s, _project, build)) =
        session("nested-cite", &[("main.tex", main), ("refs.bib", bib)])
    else {
        return;
    };
    match wait_converged(&s) {
        Event::LayoutUpdate { convergence, .. } => assert_eq!(convergence, Convergence::Converged),
        _ => unreachable!(),
    }
    let bbl: Vec<String> = ["pass-0", "pass-1"]
        .iter()
        .filter_map(|d| std::fs::read_to_string(build.join("bg").join(d).join("main.bbl")).ok())
        .collect();
    assert!(
        bbl.iter().any(|t| t.contains("{second}")),
        "the cited entry is not in the .bbl"
    );
}

#[test]
fn biber_runs_again_for_a_changed_database_and_not_for_an_edit() {
    if std::process::Command::new("biber")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("SKIP: no biber");
        return;
    }
    let main = "\\documentclass{article}\n\\usepackage[backend=biber]{biblatex}\n\
                \\addbibresource{refs.bib}\n\\begin{document}\n\
                First paragraph cites the book~\\cite{knuth1984} in running text.\n\n\
                A second paragraph without citations.\n\\printbibliography\n\\end{document}\n";
    let Some((s, project, build)) = session("biber", &[("main.tex", main), ("refs.bib", BIB)])
    else {
        return;
    };
    // of the last pass: `main.blg` has the time of its Biber run
    let last = |ext: &str| {
        ["pass-0", "pass-1"]
            .iter()
            .map(|d| build.join("bg").join(d))
            .filter(|d| d.join("main.rtex.json").exists())
            .max_by_key(|d| {
                let json = std::fs::metadata(d.join("main.rtex.json")).unwrap();
                json.modified().unwrap()
            })
            .and_then(|d| std::fs::read_to_string(d.join(format!("main.{ext}"))).ok())
            .unwrap()
    };
    wait_converged(&s);
    let (blg, bbl) = (last("blg"), last("bbl"));
    assert!(bbl.contains("Knuth"), "{bbl}");
    std::thread::sleep(Duration::from_millis(1100));
    insert_after(&s, &project, "A second paragraph", " with more words");
    s.request_layout();
    wait_converged(&s);
    assert_eq!(last("blg"), blg, "Biber ran for an edit in the text");
    assert_eq!(last("bbl"), bbl);
    std::fs::write(project.join("refs.bib"), BIB.replace("Knuth", "Lamport")).unwrap();
    s.request_layout();
    wait_converged(&s);
    let bbl = last("bbl");
    assert!(bbl.contains("Lamport") && !bbl.contains("Knuth"), "{bbl}");
}

#[test]
fn makeindex_runs_between_passes() {
    // makeindex with no file reads stdin (empty here) and writes stdout
    let have_makeindex = std::process::Command::new("makeindex")
        .arg("-q")
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok();
    if !have_makeindex {
        eprintln!("SKIP: no makeindex");
        return;
    }
    let main = "\\documentclass{article}\n\\usepackage{makeidx}\n\\makeindex\n\
                \\begin{document}\nAardvarks\\index{aardvark} and zebras\\index{zebra}.\n\
                \\printindex\n\\end{document}\n";
    let Some((s, _project, build)) = session("makeindex", &[("main.tex", main)]) else {
        return;
    };
    match wait_converged(&s) {
        Event::LayoutUpdate { convergence, .. } => {
            assert!(
                matches!(convergence, Convergence::Converged),
                "{convergence:?}"
            )
        }
        _ => unreachable!(),
    }
    let ind: Vec<String> = ["pass-0", "pass-1"]
        .iter()
        .filter_map(|d| std::fs::read_to_string(build.join("bg").join(d).join("main.ind")).ok())
        .collect();
    assert!(
        ind.iter()
            .any(|t| t.contains("aardvark") && t.contains("zebra")),
        "no index written: {ind:?}"
    );
}

#[test]
fn glossaries_first_use_does_not_leak_between_live_compiles() {
    // \gls sets the entry's first-use switch globally: compiled live, the first compile would
    // leave it set in the server and every later one would print the short form where the
    // document (first use) prints the long one
    let have_glossaries = std::process::Command::new("kpsewhich")
        .arg("glossaries.sty")
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false);
    if !have_glossaries {
        eprintln!("SKIP: no glossaries.sty");
        return;
    }
    let main = "\\documentclass{article}\n\\usepackage[acronym]{glossaries}\n\
                \\makenoidxglossaries\n\\newacronym{cpu}{CPU}{central processing unit}\n\
                \\begin{document}\nA paragraph that mentions the \\gls{cpu} for the first time.\n\n\
                A second paragraph.\n\\end{document}\n";
    let Some((s, project, _)) = session("glossaries", &[("main.tex", main)]) else {
        return;
    };
    wait_converged(&s);
    let mut seen = 0;
    for word in [" x", " y", " z"] {
        insert_after(&s, &project, "for the first time", word);
        // the edits go to the session's copy; the next insertion point is unchanged on disk,
        // so each word lands before the previous one
        let (ev, _) = s.wait_for(Duration::from_secs(30), |e| {
            matches!(
                e,
                Event::ParagraphUpdate { .. } | Event::BackgroundScheduled { .. }
            )
        });
        match ev {
            Some(Event::ParagraphUpdate { status, dl, .. }) => {
                assert_eq!(status, "ok");
                let text: String = dl
                    .lines
                    .iter()
                    .flat_map(|l| l.items.iter())
                    .filter_map(|i| match i {
                        rtex_dl::Item::Glyph { char, .. } => char::from_u32(*char as u32),
                        _ => None,
                    })
                    .collect();
                assert!(
                    text.contains("centralprocessingunit"),
                    "short form live: {text}"
                );
                seen += 1;
            }
            other => panic!("the unit is not live: {other:?}"),
        }
    }
    assert_eq!(seen, 3);
}

#[test]
fn imakeidx_options_reach_the_index_program() {
    let have_imakeidx = std::process::Command::new("kpsewhich")
        .arg("imakeidx.sty")
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false);
    if !have_imakeidx {
        eprintln!("SKIP: no imakeidx.sty");
        return;
    }
    // the style puts a marker before each letter group: present only if `-s marker.ist` was used
    let ist = "headings_flag 1\nheading_prefix \"\\\\item RTEXMARK \"\nheading_suffix \"\"\n";
    let main = "\\documentclass{article}\n\\usepackage{imakeidx}\n\
                \\makeindex[options=-s marker.ist]\n\\begin{document}\n\
                Aardvarks\\index{aardvark} and zebras\\index{zebra}.\n\
                \\printindex\n\\end{document}\n";
    let Some((s, _project, build)) =
        session("imakeidx", &[("main.tex", main), ("marker.ist", ist)])
    else {
        return;
    };
    wait_converged(&s);
    let ind: Vec<String> = ["pass-0", "pass-1"]
        .iter()
        .filter_map(|d| std::fs::read_to_string(build.join("bg").join(d).join("main.ind")).ok())
        .collect();
    assert!(
        ind.iter().any(|t| t.contains("RTEXMARK")),
        "the document's index style was not used: {ind:?}"
    );
}

#[test]
fn a_main_file_in_a_subfolder_reads_paths_relative_to_its_own_folder() {
    // as `latexmk -cd` compiles it: `\input{body}` is cv/sop/body.tex, the bibliography is two
    // folders up, and the bibliography style sits at the project root
    let Ok(plain) = std::process::Command::new("kpsewhich")
        .arg("plain.bst")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    else {
        eprintln!("SKIP: no kpsewhich");
        return;
    };
    let Ok(bst) = std::fs::read_to_string(&plain) else {
        eprintln!("SKIP: no plain.bst");
        return;
    };
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{body}\n\n\
                A paragraph that cites the book~\\cite{knuth1984}.\n\n\
                \\bibliographystyle{projectplain}\n\\bibliography{../../references}\n\
                \\end{document}\n";
    let Some((s, _project, build)) = session_with_main(
        "subfolder",
        "cv/sop/sop.tex",
        &[
            ("cv/sop/sop.tex", main),
            (
                "cv/sop/body.tex",
                "A paragraph from the folder of the main file.\n",
            ),
            // a same-named file at the top must not win over the one next to the main file
            ("body.tex", "\\typeout{RTEX read the top-level body.tex}\n"),
            // nor a folder with the main file's name
            ("sop/notes.txt", ""),
            ("references.bib", BIB),
            ("projectplain.bst", &bst),
        ],
    ) else {
        return;
    };
    match wait_converged(&s) {
        Event::LayoutUpdate { convergence, .. } => {
            assert!(
                matches!(convergence, Convergence::Converged),
                "{convergence:?}"
            )
        }
        _ => unreachable!(),
    }
    let pass = ["pass-0", "pass-1"]
        .iter()
        .map(|d| build.join("bg").join(d))
        .filter(|d| d.join("sop.log").exists())
        .max_by_key(|d| {
            std::fs::metadata(d.join("sop.log"))
                .unwrap()
                .modified()
                .unwrap()
        })
        .expect("no pass log");
    let log = std::fs::read_to_string(pass.join("sop.log")).unwrap();
    assert!(
        !log.contains("body.tex' not found"),
        "\\input missed:\n{log}"
    );
    assert!(
        !log.contains("RTEX read the top-level body.tex"),
        "\\input took the top-level file:\n{log}"
    );
    assert!(!log.contains("undefined"), "citation undefined:\n{log}");
    let bbl = std::fs::read_to_string(pass.join("sop.bbl")).unwrap_or_default();
    assert!(bbl.contains("Knuth"), "no bibliography: {bbl:?}");
}

#[test]
fn a_subfile_is_read_from_the_copy_and_its_units_have_source_spans() {
    // subfiles loads with \subimport, which tries the \input@path entries before the bare name:
    // the real project folder there made TeX read the saved file (not the editor's text) and
    // report it by its absolute path, so no unit of the subfile had a span (plugin #40)
    if std::process::Command::new("kpsewhich")
        .arg("subfiles.sty")
        .output()
        .map_or(true, |o| o.stdout.is_empty())
    {
        eprintln!("SKIP: no subfiles.sty");
        return;
    }
    let main = "\\documentclass{article}\n\\usepackage{subfiles}\n\\begin{document}\n\
                A paragraph of the main file.\n\n\\subfile{body/one}\n\\end{document}\n";
    let one = "\\documentclass[../main.tex]{subfiles}\n\\begin{document}\n\
               A paragraph of the subfile.\n\\end{document}\n";
    let Some((s, _project, _)) = session("subfiles", &[("main.tex", main), ("body/one.tex", one)])
    else {
        return;
    };
    let in_subfile = |s: &Session| -> Vec<_> {
        s.layout_units()
            .into_iter()
            .filter(|u| u.file.as_deref().is_some_and(|f| f.ends_with("one.tex")))
            .collect()
    };
    wait_converged(&s);
    let units = in_subfile(&s);
    assert_eq!(units.len(), 1, "{units:?}");
    assert!(
        units
            .iter()
            .all(|u| u.file.as_deref() == Some("./body/one.tex") && u.span.is_some()),
        "{units:?}"
    );
    // an unsaved edit of the subfile reaches the full compile
    let at = one.find("subfile.").unwrap() + "subfile.".len();
    s.apply_edit(
        "body/one.tex",
        Edit {
            start_byte: at,
            end_byte: at,
            text: "\n\nA paragraph typed in the editor.".into(),
        },
    )
    .unwrap();
    let t0 = std::time::Instant::now();
    while in_subfile(&s).len() < 2 && t0.elapsed() < Duration::from_secs(180) {
        let _ = s.wait_for(Duration::from_secs(5), |e| {
            matches!(e, Event::LayoutUpdate { .. })
        });
    }
    let units = in_subfile(&s);
    assert_eq!(units.len(), 2, "{units:?}");
    assert!(units.iter().all(|u| u.span.is_some()), "{units:?}");
}
