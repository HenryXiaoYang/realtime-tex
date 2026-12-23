//! The AMS classes set `\subsection` and `\subsubsection` run-in, like `\paragraph`: the heading
//! and the paragraph or list that sets its title are one unit, live as in the full run.
//! Skipped without lualatex or the class.

mod common;

const PAR: &str = "Ordinary words fill this paragraph so that it runs over a line or two of the \
                   page and shows where its title would stand.";

#[test]
fn run_in_headings_go_live_with_the_paragraph_that_sets_their_title() {
    for class in ["amsart", "amsproc", "amsbook"] {
        let main = format!(
            "\\documentclass{{{class}}}\n\\begin{{document}}\n\
             \\section{{One}}\n{PAR}\n\n\\subsection{{Two}}\\label{{two}}\n\n{PAR}\n\n{PAR}\n\n\
             \\subsection*{{Three}}\n{PAR}\n\n\\subsubsection{{Four}} {PAR}\n\n\
             \\subsection{{Five}}\n\\begin{{enumerate}}\n\\item {PAR}\n\\end{{enumerate}}\n\n{PAR}\n\
             \\end{{document}}\n"
        );
        let class_file = format!("{class}.cls");
        let Some(units) = common::units(class, &[("main.tex", &main)], &[&class_file]) else {
            return;
        };
        let live = |u: &&common::Unit| matches!(u.verdict, Some(Ok(())));
        assert!(units.iter().all(|u| live(&u)), "{class}: {units:?}");
        let headings = units.iter().filter(|u| u.name.starts_with("heading:sub"));
        assert_eq!(headings.count(), 4, "{class}: {units:?}");
    }
}
