//! ctex/luatexja under LuaLaTeX: a CJK paragraph and a mixed CJK/Latin one must compile live
//! exactly as the full run sets them. The fast compile feeds the unit's source with `tex.print`,
//! which does not run the `process_input_buffer` hook ctex/luatexja uses to keep a source line
//! break between CJK characters from becoming a space; the serve runs that hook first. Skipped
//! without lualatex or ctexart.cls.

mod common;

use common::{differing, Unit};

fn units(name: &str, body: &str) -> Option<Vec<Unit>> {
    let main = format!(
        "\\documentclass[zihao=-4,oneside]{{ctexart}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n"
    );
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
