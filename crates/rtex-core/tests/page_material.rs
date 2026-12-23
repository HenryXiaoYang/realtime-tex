//! What a unit hands to the page builder (footnote text, a float) is not one of its rows, and
//! every other line is: the rows of environments and displays are those the live engine
//! typesets. Words that babel or KOMA-Script change in the body reach it too. Skipped
//! without lualatex.

mod common;

use common::Unit;
use rtex_core::eligibility::Reason;

fn check(name: &str, main: &str, needs: &[&str], expected: &[&str]) -> Option<Vec<Unit>> {
    let units = common::units(name, &[("main.tex", main)], needs)?;
    let names: Vec<&str> = units.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, expected, "{units:?}");
    let differing = common::differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
    Some(units)
}

#[test]
fn footnotes_in_environments_are_not_their_rows() {
    let main = "\\documentclass{article}\n\\usepackage{amsthm}\n\\begin{document}\n\
        \\begin{proof}\nA statement\\footnote{The text of a note, with \\[ a = b \\] in it.} and \
        more of it.\n\\end{proof}\n\n\
        \\begin{itemize}\n\\item One.\\footnote{Another note.}\n\\item Two.\n\\end{itemize}\n\n\
        \\begin{quote}\n\\footnotetext{A note before the text.}Quoted.\n\\end{quote}\n\
        \\end{document}\n";
    if let Some(units) = check(
        "env-footnotes",
        main,
        &["amsthm.sty"],
        &["env:proof", "env:itemize", "env:quote"],
    ) {
        assert!(units.iter().all(|u| u.verdict.is_some()), "{units:?}");
    }
}

/// A float in a proof is refused: LaTeX has 52 boxes for floats, each live compile would take
/// one, and the output routine that gives them back never runs there. One that stays in the
/// text (`[H]`) is an ordinary part of the proof.
#[test]
fn a_float_in_an_environment_waits_for_the_pass() {
    let proof = |place: &str| {
        format!(
            "\\begin{{proof}}\nBefore.\n\\begin{{figure}}[{place}]\n\\rule{{2cm}}{{1cm}}\n\
             \\caption{{A figure.}}\n\\end{{figure}}\nAfter.\n\\end{{proof}}\n\n"
        )
    };
    let main = format!(
        "\\documentclass{{article}}\n\\usepackage{{amsthm,float}}\n\\begin{{document}}\n{}{}\
         \\end{{document}}\n",
        proof("t"),
        proof("H")
    );
    if let Some(units) = check(
        "env-floats",
        &main,
        &["float.sty"],
        &["env:proof", "env:proof"],
    ) {
        assert_eq!(units[0].reasons, [Reason::FloatInEnvironment]);
        assert!(units[1].verdict.is_some(), "{units:?}");
    }
}

/// `\intertext` is a paragraph inside the display, and so is the line amsmath gives a number
/// that has no room beside its formula.
#[test]
fn paragraphs_in_a_display_are_rows() {
    let main = "\\documentclass{article}\n\\usepackage{amsmath}\n\\begin{document}\n\
        Text before\n\\begin{align}\na &= b \\\\\n\\intertext{and words between the lines}\n\
        c &= d\n\\end{align}\nand after it.\n\n\
        Text before\n\\begin{align}\n\\begin{split}\n\
        a+a+a+a+a+a+a+a+a+a+a+a+a+a+a &= b+b+b+b+b+b+b+b+b+b+b+b+b+b+b+b\\\\\n&= c\n\
        \\end{split}\n\\end{align}\nand after it.\n\\end{document}\n";
    if let Some(units) = check(
        "display-paragraphs",
        main,
        &["amsmath.sty"],
        &["par:", "par:"],
    ) {
        assert!(units.iter().all(|u| u.verdict.is_some()), "{units:?}");
    }
}

/// Old classes (mn2e) print the marks of `\thanks` and of footnotes with two definitions of
/// `\@makefnmark`, and switch in `\maketitle`.
#[test]
fn a_footnote_mark_changed_by_the_title_reaches_the_live_engine() {
    let main = "\\documentclass{article}\n\\makeatletter\n\
        \\renewcommand\\maketitle{\\renewcommand\\@makefnmark{[\\@thefnmark]}}\n\\makeatother\n\
        \\begin{document}\n\\maketitle\n\nWords\\footnote{Note.} and more.\n\\end{document}\n";
    if let Some(units) = check("fnmark", main, &[], &["par:"]) {
        assert!(units.iter().all(|u| u.verdict.is_some()), "{units:?}");
    }
}

/// `\renewcaptionname` acts from where it stands: the captions before it keep the old word.
#[test]
fn caption_names_changed_in_the_body_reach_the_live_engine() {
    let figure = "\\begin{figure}[h]\n\\rule{2cm}{1cm}\n\\caption{A figure.}\n\\end{figure}\n\n";
    let main = format!(
        "\\documentclass{{scrartcl}}\n\\usepackage[english]{{babel}}\n\\begin{{document}}\n\
         {figure}\\renewcaptionname{{english}}{{\\figurename}}{{Fig.}}\n\n{figure}\\end{{document}}\n"
    );
    if let Some(units) = check(
        "caption-names",
        &main,
        &["scrartcl.cls", "babel.sty"],
        &["env:figure", "env:figure"],
    ) {
        assert!(units.iter().all(|u| u.verdict.is_some()), "{units:?}");
    }
}
