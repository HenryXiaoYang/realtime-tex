//! A biblatex document on a machine without biber (its own test binary: it replaces `PATH`).
//! Skipped without lualatex.
#![cfg(unix)]

use rtex_core::session::CompileStatus;
use rtex_core::texlive::TexLive;
use rtex_core::{Convergence, Event, Session, SessionConfig};
use std::time::Duration;

#[test]
fn a_document_shows_and_exports_its_pages_without_biber() {
    let Ok(tl) = TexLive::discover() else {
        eprintln!("SKIP: no lualatex");
        return;
    };
    let root = std::env::temp_dir().join(format!("rtex-nobiber-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (project, bin) = (root.join("project"), root.join("bin"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    for program in std::fs::read_dir(tl.lualatex.parent().unwrap()).unwrap() {
        let program = program.unwrap();
        if program.file_name() != "biber" {
            std::os::unix::fs::symlink(program.path(), bin.join(program.file_name())).unwrap();
        }
    }
    // SAFETY: this binary holds one test, which has started no thread yet.
    unsafe {
        std::env::set_var("PATH", &bin);
        std::env::remove_var("RTEX_TEXLIVE_BIN");
    }
    std::fs::write(
        project.join("main.tex"),
        "\\documentclass{article}\n\\usepackage[backend=biber]{biblatex}\n\
         \\addbibresource{refs.bib}\n\\begin{document}\n\
         A paragraph that cites a book~\\cite{knuth1984}.\n\\printbibliography\n\\end{document}\n",
    )
    .unwrap();
    std::fs::write(
        project.join("refs.bib"),
        "@book{knuth1984,author={Donald E. Knuth},title={The TeXbook},year={1984}}\n",
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    let s = Session::open(cfg).unwrap();

    let (layout, before) = s.wait_for(Duration::from_secs(180), |e| {
        matches!(e, Event::LayoutUpdate { convergence, .. }
            if !matches!(convergence, Convergence::Converging { .. }))
    });
    let Some(Event::LayoutUpdate {
        compile,
        convergence,
        pages_total,
        ..
    }) = layout
    else {
        panic!("no settled layout");
    };
    assert_eq!(compile, CompileStatus::Ok);
    assert_eq!(convergence, Convergence::Converged);
    assert_eq!(pages_total, 1);
    let shown = before
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Diagnostics { source, items } if source == "background" => Some(items),
            _ => None,
        })
        .expect("the layout's diagnostics");
    assert!(
        shown
            .iter()
            .any(|d| d.severity == "warning" && d.message.contains("biber could not be run")),
        "nothing says that biber is missing: {shown:?}"
    );

    let out = root.join("out.pdf");
    s.export_pdf(&out);
    let (exported, _) = s.wait_for(Duration::from_secs(180), |e| {
        matches!(e, Event::PdfExported { .. })
    });
    let Some(Event::PdfExported {
        status,
        path,
        converged,
        ..
    }) = exported
    else {
        panic!("no export result");
    };
    assert_eq!(status, CompileStatus::Ok);
    assert_eq!(path, Some(out.clone()));
    assert!(!converged, "the PDF lacks its bibliography");
    assert!(out.is_file());
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}
