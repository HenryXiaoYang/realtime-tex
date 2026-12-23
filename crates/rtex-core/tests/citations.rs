//! The labels of the last pass reach the live engine as TeX reads them from the `.aux`. Skipped
//! without lualatex.

mod common;

/// Bibliography styles write `Smith et~al.` with an active character.
#[test]
fn a_tie_in_a_citation_label_is_live() {
    let main =
        "\\documentclass{article}\n\\begin{document}\nAs \\cite{a} found, and \\cite{b}.\n\n\
        \\begin{thebibliography}{9}\n\\bibitem[Smith et~al.]{a} A.\n\\bibitem[Doe]{b} B.\n\
        \\end{thebibliography}\n\\end{document}\n";
    let aux = "\\relax\n\\bibcite{a}{Smith et~al.}\n\\bibcite{b}{Doe}\n";
    let files = [("main.tex", main), ("main.aux", aux)];
    let Some(units) = common::units("cite-tie", &files, &[]) else {
        return;
    };
    assert!(matches!(units[0].verdict, Some(Ok(()))), "{units:?}");
}
