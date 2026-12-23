//! `\appendix`, `\frontmatter` and `\backmatter` change more than counters: the word before a
//! chapter's number, or whether it has one. A chapter edited after them must look live as it does
//! in the full run. Skipped without lualatex or the class.

mod common;

use common::differing;

fn chapters(class: &str) {
    let main = format!(
        "\\documentclass{{{class}}}\n\\begin{{document}}\n\\frontmatter\n\\chapter{{Preface}}\nText.\n\
         \\mainmatter\n\\chapter{{First}}\nText.\n\\section{{Inside}}\nText.\n\
         \\appendix\n\\chapter{{Proofs}}\nText.\n\\section{{Inside}}\nText.\n\
         \\backmatter\n\\chapter{{Notes}}\nText.\n\\end{{document}}\n"
    );
    let Some(units) = common::units(
        &format!("matter-{class}"),
        &[("main.tex", &main)],
        &[&format!("{class}.cls")],
    ) else {
        return;
    };
    let live = units
        .iter()
        .filter(|u| u.name == "heading:chapter" && u.verdict.is_some())
        .count();
    assert_eq!(live, 4, "{class}: {units:?}");
    let differing = differing(&units);
    assert!(
        differing.is_empty(),
        "{class}: differ from the full run: {differing:?}"
    );
}

#[test]
fn chapters_around_the_main_matter_of_a_book() {
    chapters("book");
}

/// amsbook has no `\@chapapp`: `\appendix` and `\backmatter` set `\chaptername`, the latter to
/// `\relax`.
#[test]
fn chapters_around_the_main_matter_of_an_amsbook() {
    chapters("amsbook");
}

/// KOMA-Script makes `\frontmatter` with `\NewDocumentCommand`, memoir in two steps.
#[test]
fn chapters_around_the_main_matter_of_koma_and_memoir() {
    chapters("scrbook");
    chapters("memoir");
}
