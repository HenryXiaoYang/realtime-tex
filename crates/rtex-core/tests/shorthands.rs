//! A character that is active in the document (babel's `"` in German) is read as such in the text
//! and in the labels, and does not keep the live engine from starting. Skipped without lualatex.

mod common;

#[test]
fn a_document_with_active_characters_is_live() {
    // like babel-german, which not every TeX installation has; `>` and `=` as in other languages
    let main = "\\documentclass{article}\n\
        \\AtBeginDocument{\\catcode`\\\"13 \\catcode`\\>13 \\catcode`\\=13 }\n\
        \\begingroup\\catcode`\\\"13 \\gdef\"#1{\\\"#1}\\catcode`\\>13 \\gdef>{\\char62 }\n\
        \\catcode`\\=13 \\gdef={\\char61 }\\endgroup\n\
        \\begin{document}\nF\"ur $a>b$ siehe \\cite{m} $=$.\n\n\\begin{thebibliography}{9}\n\
        \\bibitem[M\"uller et~al.]{m} M.\n\\end{thebibliography}\n\\end{document}\n";
    // babel writes the \catcode into the .aux as well
    let aux = "\\relax\n\\catcode`\\\"13\n\\bibcite{m}{M\"uller et~al.}\n";
    let files = [("main.tex", main), ("main.aux", aux)];
    let Some(units) = common::units("shorthands", &files, &[]) else {
        return;
    };
    assert!(matches!(units[0].verdict, Some(Ok(()))), "{units:?}");
}

/// `\useshorthands` and `\MakeShortVerb` in the preamble make a character active before the
/// driver's lines.
#[test]
fn a_character_active_in_the_preamble_is_live() {
    let main = "\\documentclass{article}\n\\catcode`\\\"13 \\def\"{Q}\\catcode`\\:13 \\def:{R}\n\
        \\begin{document}\nA \" and : here.\n\\end{document}\n";
    let Some(units) = common::units("active-preamble", &[("main.tex", main)], &[]) else {
        return;
    };
    assert!(matches!(units[0].verdict, Some(Ok(()))), "{units:?}");
}
