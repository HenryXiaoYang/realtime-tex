//! ctex/luatexja under LuaLaTeX: a CJK paragraph and a mixed CJK/Latin one must compile live
//! exactly as the full run sets them. ctex/luatexja uses the `process_input_buffer` hook to keep a
//! source line break between CJK characters from becoming a space, and `tex.print` does not run it;
//! the serve reads the unit's source from a file then. Skipped without lualatex or ctexart.cls.

mod common;

use common::{differing, Unit};

fn units(name: &str, body: &str) -> Option<Vec<Unit>> {
    units_of(name, "\\documentclass[zihao=-4,oneside]{ctexart}", body)
}

fn units_of(name: &str, preamble: &str, body: &str) -> Option<Vec<Unit>> {
    let main = format!("{preamble}\n\\begin{{document}}\n{body}\n\\end{{document}}\n");
    common::units(
        &format!("ctex-{name}"),
        &[("main.tex", &main)],
        // ctex's default Chinese fontset on Linux is fandol; a TeX Live without it (a minimal
        // install) skips the test rather than failing to typeset the document
        &["ctexart.cls", "luatexja.sty", "FandolSong-Regular.otf"],
    )
}

/// A source line break inside a CJK run contributes no space, so the live compile's glyphs line up
/// with the full run's. A break after a Latin word still contributes its space.
#[test]
fn cjk_and_mixed_paragraphs_keep_their_line_ends() {
    // every source line ends inside a CJK run (no space at any of the breaks)
    let cjk = "哈哈哈哈哈哈哈哈\n哈哈哈哈哈哈哈哈\n哈哈哈哈哈哈哈哈\n\
               哈哈哈哈哈哈哈哈\n哈哈哈哈哈哈哈哈\n哈哈哈哈哈哈哈哈\n\
               哈哈哈哈哈哈哈哈\n";
    // mixed: a CJK line end, another CJK line end, then a Latin line end (which keeps its space)
    // followed by CJK, and the spaces written in the source stay where they are
    let mixed = "中文 mixed with English 混排段落\n\
                 第二行 has some Latin words 和一些中文\n\
                 fourth line ends with Latin\n\
                 第五行 继续中文 直到够长\n";
    let body = format!("{cjk}\n\n{mixed}\n");
    let Some(units) = units("lineends", &body) else {
        return;
    };
    eprintln!("units: {units:?}");
    // at least one paragraph went live and was compared (otherwise the check proves nothing)
    assert!(
        units.iter().any(|u| u.verdict.is_some()),
        "no unit was compiled live: {units:?}"
    );
    let differing = differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
}

/// In verbatim material the line ends are text, and the hook, which looks at the catcodes in force
/// when TeX reads the line, leaves them alone. luatexja's listings support adds a hook of its own
/// inside `lstlisting`.
#[test]
fn cjk_verbatim_material_keeps_its_lines() {
    let lines = "第一行中文\n第二行中文 code\n第三行中文";
    let body = format!(
        "说明文字：\n\\begin{{verbatim}}\n{lines}\n\\end{{verbatim}}\n\n\
         \\begin{{lstlisting}}\n{lines}\n\\end{{lstlisting}}\n\n\
         \\begin{{quote}}\n{lines}\n\\end{{quote}}\n"
    );
    let Some(units) = units_of(
        "verbatim",
        "\\documentclass{ctexart}\n\\usepackage{listings}",
        &body,
    ) else {
        return;
    };
    let live = units.iter().filter(|u| u.verdict.is_some()).count();
    assert_eq!(live, 3, "{units:?}");
    let differing = differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
}

/// A chapter that starts after a blank page: the `\hbox{}` `\cleardoublepage` puts on that page is
/// no row of the chapter's unit, although luatexja puts a whatsit into it. With it the live chapter
/// was placed at the top of the blank page. `\appendix` changes ctex's own macros.
#[test]
fn a_ctex_chapter_after_a_blank_page_has_its_own_rows() {
    let Some(units) = units_of(
        "chapter",
        "\\documentclass{ctexbook}",
        "\\chapter{第一}\n正文。\n\n\\appendix\n\\chapter{附加}\n正文。",
    ) else {
        return;
    };
    let chapters = units
        .iter()
        .filter(|u| u.name == "heading:chapter" && u.verdict.is_some())
        .count();
    assert_eq!(chapters, 2, "{units:?}");
    let differing = differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
}
