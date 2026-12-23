//! What a unit hands to the page builder (footnote text) is not one of its rows, and
//! every other line is: the rows of environments and displays are those the live engine
//! typesets. Skipped without lualatex.

mod common;

use common::Unit;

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
