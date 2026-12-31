//! Containers (`spacing`, `multicols`, `CJK*` around whole sections): every heading, paragraph and
//! list in one is a unit of its own, and its live compile equals its rows on the pages. Cases
//! whose package is not installed are skipped, and all without lualatex.

mod common;
use common::{units, Unit};
use rtex_core::capture::run_capture_with;
use rtex_core::eligibility::Reason;
use rtex_core::texlive::TexLive;
use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::path::PathBuf;
use std::time::Duration;

const WORDS: &str = "The model was measured with a sample of buffer and the rate is shown in that \
                     fit, so the yield of each protein is bound to the curve of the first assay.";

/// The units of a document with a section inside `begin` and `end`, whose last paragraph the
/// `\end` follows without a blank line.
fn section_in(name: &str, packages: &str, begin: &str, end: &str, needs: &str) -> Vec<Unit> {
    let main = format!(
        "\\documentclass{{article}}\n{packages}\n\\begin{{document}}\nBefore. {WORDS}\n\n{begin}\n\
         \\section{{Inside}}\n\nFirst. {WORDS}\n\n\\emph{{Second.}} {WORDS} {WORDS}\n\n\
         \\begin{{itemize}}\n\\item Listed. {WORDS}\n\\end{{itemize}}\n\n\
         {{\\bfseries Third.}} {WORDS}\n{end}\n\nAfter. {WORDS}\n\\end{{document}}\n"
    );
    units(name, &[("main.tex", &main)], &[needs]).unwrap_or_default()
}

/// Every unit with text is live, but the `refused` ones.
fn check(units: Vec<Unit>, refused: &[(&str, Reason)]) {
    if units.is_empty() {
        return; // skipped
    }
    for start in [
        "Before",
        "\\section",
        "First",
        "\\emph",
        "\\begin{itemize}",
        "{\\bf",
        "After",
    ] {
        let unit = units.iter().find(|u| u.source.starts_with(start));
        let unit = unit.unwrap_or_else(|| panic!("no unit {start}: {units:#?}"));
        match refused.iter().find(|(s, _)| *s == start) {
            Some((_, why)) => assert_eq!(unit.reasons, std::slice::from_ref(why), "{unit:#?}"),
            None => assert_eq!(unit.verdict, Some(Ok(())), "{unit:#?}"),
        }
    }
}

#[test]
fn line_spacing() {
    let setspace = "\\usepackage{setspace}";
    let spacing = ("\\begin{spacing}{1.7} % loose\n\\small", "\\end{spacing}");
    check(
        section_in("spacing", setspace, spacing.0, spacing.1, "setspace.sty"),
        &[],
    );
    let double = format!("{setspace}\\doublespacing");
    let single = ("\\begin{singlespace*}", "\\end{singlespace*}");
    check(
        section_in("single", &double, single.0, single.1, "setspace.sty"),
        &[],
    );
}

#[test]
fn columns() {
    let multicol = "\\usepackage{multicol}";
    let two = (
        "\\begin{multicols}{2}[\\section{Notes}]\n\\small",
        "\\end{multicols}",
    );
    check(
        section_in("two", multicol, two.0, two.1, "multicol.sty"),
        &[],
    );
    let three = ("\\begin{multicols*}{3}", "\\end{multicols*}");
    check(
        section_in("three", multicol, three.0, three.1, "multicol.sty"),
        &[],
    );
}

#[test]
fn page_and_margins() {
    let landscape = ("\\begin{landscape}", "\\end{landscape}");
    let lscape = "\\usepackage{lscape}";
    check(
        section_in("landscape", lscape, landscape.0, landscape.1, "lscape.sty"),
        &[],
    );
    // a list: its first paragraph is the one of an \item
    let narrow = ("\\begin{adjustwidth}{1cm}{2cm}", "\\end{adjustwidth}");
    let changepage = "\\usepackage{changepage}";
    check(
        section_in("narrow", changepage, narrow.0, narrow.1, "changepage.sty"),
        &[("\\section", Reason::NonDefaultEverypar)],
    );
}

/// `\end{CJK*}` and `\end{otherlanguage}` leave the paragraph above them open.
#[test]
fn language() {
    let cjk = ("\\begin{CJK*}{UTF8}{gbsn}", "\\end{CJK*}");
    let package = "\\usepackage{CJKutf8}";
    check(section_in("cjk", package, cjk.0, cjk.1, "CJKutf8.sty"), &[]);
    let german = ("\\begin{otherlanguage}{ngerman}", "\\end{otherlanguage}");
    let babel = "\\usepackage[ngerman,english]{babel}";
    check(
        section_in("german", babel, german.0, german.1, "ngermanb.ldf"),
        &[],
    );
}

/// Columns with `text` in them and the full width below them, in a folder of its own.
fn columns_project(name: &str, text: &str) -> Option<PathBuf> {
    if TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let main = format!(
        "\\documentclass{{article}}\n\\usepackage{{multicol}}\n\\begin{{document}}\n\
         \\begin{{multicols}}{{2}}\n{text}\\end{{multicols}}\n\nWide. {WORDS}\n\\end{{document}}\n"
    );
    let root = std::env::temp_dir().join(format!("rtex-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("main.tex"), main).unwrap();
    Some(root)
}

/// multicol builds the box around the columns while a paragraph is open: it is no line of it.
#[test]
fn a_page_of_columns_has_its_lines() {
    let text = format!("{WORDS}\n\n").repeat(100);
    let Some(root) = columns_project("full-columns", &text) else {
        return;
    };
    let tl = TexLive::discover().unwrap();
    let out = root.join("out");
    let cap = run_capture_with(&tl, &root, "main.tex", &out, true, "", None).unwrap();
    assert!(cap.json.pages > 2);
    let lines = cap.page(1).unwrap().lines.len();
    let _ = std::fs::remove_dir_all(&root);
    assert!(lines > 60, "{lines} lines on a full page");
}

/// A paragraph typed below the columns is not as narrow as the last one in them.
#[test]
fn a_new_paragraph_borrows_from_its_own_container() {
    let Some(root) = columns_project("below-columns", &format!("Narrow. {WORDS}\n")) else {
        return;
    };
    let session = Session::open(SessionConfig::new(&root, "main.tex")).unwrap();
    let settled = |e: &Event| matches!(e, Event::LayoutUpdate { convergence, .. } if matches!(convergence, Convergence::Converged));
    assert!(session
        .wait_for(Duration::from_secs(120), settled)
        .0
        .is_some());
    let at = session
        .document_text("main.tex")
        .unwrap()
        .find("Wide")
        .unwrap();
    let edit = Edit {
        start_byte: at,
        end_byte: at,
        text: format!("New. {WORDS}\n\n"),
    };
    let new = session.apply_edit("main.tex", edit).unwrap().outcome.added;
    let update =
        |e: &Event| matches!(e, Event::ParagraphUpdate { par_id, .. } if new.contains(par_id));
    let (update, _) = session.wait_for(Duration::from_secs(60), update);
    session.close();
    let _ = std::fs::remove_dir_all(&root);
    let Some(Event::ParagraphUpdate { dl, .. }) = update else {
        panic!("no live result")
    };
    assert_eq!(dl.lines[0].w, 345 * 65536, "article's \\textwidth");
}
