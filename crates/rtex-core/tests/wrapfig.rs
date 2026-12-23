//! Text beside a wrapfig figure has short lines. Paragraphs there go live in that shape, except
//! the one whose first line holds the figure; so do not lists. Skipped without lualatex or the
//! package.

mod common;

use rtex_core::eligibility::Reason;

#[test]
fn paragraphs_beside_a_wrapped_figure_are_live() {
    let text = "with words enough to run over more than one of its lines, which are short here";
    let main = format!(
        "\\documentclass{{article}}\n\\usepackage{{wrapfig}}\n\\begin{{document}}\n\
         Before the figure, {text}.\n\n\
         \\begin{{wrapfigure}}{{r}}{{0.5\\textwidth}}\n\\rule{{3cm}}{{5cm}}\n\\end{{wrapfigure}}\n\n\
         First beside it, {text}.\n\nSecond beside it, {text}.\n\n\
         \\begin{{itemize}}\n\\item Third beside it, {text}.\n\\end{{itemize}}\n\n\
         Last beside it, {text}; {text}; {text}; {text}; {text}; {text}.\n\n\
         After it, {text}.\n\\end{{document}}\n"
    );
    let Some(units) = common::units("wrapfig", &[("main.tex", &main)], &["wrapfig.sty"]) else {
        return;
    };
    let differing = common::differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
    let waits: Vec<bool> = units
        .iter()
        .map(|u| u.reasons.contains(&Reason::EngineFlag("parshape=1".into())))
        .collect();
    assert_eq!(waits, [false, true, false, true, false, false], "{units:?}");
    assert_eq!(units.iter().filter(|u| u.verdict.is_some()).count(), 4);
}

/// listings gives every line of a listing with `breaklines` a shape of its own.
#[test]
fn a_listing_with_broken_lines_is_live() {
    let main = "\\documentclass{article}\n\\usepackage{listings}\n\\lstset{breaklines}\n\
        \\begin{document}\nWords.\n\n\\begin{lstlisting}\nint a;\nint b;\n\\end{lstlisting}\n\
        \\end{document}\n";
    let Some(units) = common::units("breaklines", &[("main.tex", main)], &["listings.sty"]) else {
        return;
    };
    let live = |u: &common::Unit| matches!(u.verdict, Some(Ok(())));
    assert!(units.len() == 2 && units.iter().all(live), "{units:?}");
}
