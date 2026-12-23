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

/// Two authors are often `Ferrara \&\ Doe`, and names have accents (failed on TeX Live 2022).
#[test]
fn a_control_symbol_in_a_citation_label_is_live() {
    let main = r#"\documentclass{article}
\usepackage{natbib}
\begin{document}
As \citet{b} and \citet{c} found.

\begin{thebibliography}{9}
\bibitem[Ferrara \&\ Doe(2021)]{b} B.
\bibitem[M\"uller\,\{x\}(2020)]{c} C.
\end{thebibliography}
\end{document}
"#;
    let aux = r#"\relax
\bibcite{b}{{1}{2021}{{Ferrara \&\ Doe}}{{}}}
\bibcite{c}{{2}{2020}{{M\"uller\,\{x\}}}{{}}}
"#;
    let files = [("main.tex", main), ("main.aux", aux)];
    let Some(units) = common::units("cite-symbol", &files, &[]) else {
        return;
    };
    assert!(matches!(units[0].verdict, Some(Ok(()))), "{units:?}");
}
