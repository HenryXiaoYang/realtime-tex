//! A float inside a paragraph (text on the line before it, no blank line): the source is cut at
//! the float's `\end`, but the paragraph goes on in the next span. Neither span alone is what TeX
//! typesets, so both wait for the full compile. Skipped without lualatex.

mod common;

use common::differing;
use rtex_core::eligibility::Reason;
use rtex_core::{Edit, Event, Session, SessionConfig};
use std::time::Duration;

const DOC: &str = "\\documentclass{article}
\\begin{document}
An ordinary paragraph.

Before the figure.
\\begin{figure}
Body
\\caption{A caption}
\\end{figure}
After the figure the same paragraph goes on.

Before the table.
\\begin{table}
Body
\\end{table}
\\begin{itemize}
\\item The list ends the paragraph, and the unit.
\\end{itemize}

\\begin{figure}
Body
\\end{figure}
After a figure that is outside a paragraph.
\\subsection*{A heading ends a paragraph}
The last paragraph.
\\end{document}
";

#[test]
fn a_float_inside_a_paragraph_is_not_live() {
    let Some(units) = common::units("float-in-par", &[("main.tex", DOC)], &[]) else {
        return;
    };
    let differing = differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
    let split: Vec<bool> = units
        .iter()
        .map(|u| u.reasons.contains(&Reason::SplitParagraph))
        .collect();
    assert_eq!(
        split,
        [false, true, true, false, false, false, false],
        "{units:?}"
    );
}

/// The last paragraph of an `\\input` file goes on after it unless something ends it there.
#[test]
fn a_paragraph_that_leaves_its_file_is_not_live() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{a} and more of it.\n\n\
        \\input{b.1}\n\nA paragraph.\n\n\\input{c} % the file\n\\input{d}\n\\clearpage\n\n\
        \\input{e}\n\\section{A heading}\n\n\\input{f}\n\\end{document}\n";
    let text = |f: &str| format!("First of {f}.\n\nLast of {f}.\n");
    let texts = ["a", "b", "c", "d", "e", "f"].map(text);
    let names = ["a.tex", "b.1.tex", "c.tex", "d.tex", "e.tex", "f.tex"];
    let mut files = vec![("main.tex", main)];
    files.extend(names.into_iter().zip(texts.iter().map(String::as_str)));
    let Some(units) = common::units("leaves-file", &files, &[]) else {
        return;
    };
    let differing = differing(&units);
    assert!(
        differing.is_empty(),
        "differ from the full run: {differing:?}"
    );
    let split: Vec<&str> = units
        .iter()
        .filter(|u| u.reasons.contains(&Reason::SplitParagraph))
        .map(|u| u.source.lines().next().unwrap())
        .collect();
    assert_eq!(split, ["Last of a.", "Last of c."], "{units:?}");
}

/// A `$` being typed: TeX ends the paragraph itself at the blank line. The next one is its own.
#[test]
fn unclosed_math_does_not_join_the_next_paragraph() {
    let main = "\\documentclass{article}\n\\begin{document}\nAn $a+b open formula.\n\n\
        The next paragraph.\n\n\\paragraph{Title} Here a+b$ too.\n\nThe last one.\n\
        \\end{document}\n";
    let Some(units) = common::units("open-math", &[("main.tex", main)], &[]) else {
        return;
    };
    assert_eq!(units.len(), 4, "{units:?}");
    for open in [0, 2] {
        assert_eq!(units[open].reasons, [Reason::UnbalancedMath]);
    }
    let live = |u: &common::Unit| matches!(u.verdict, Some(Ok(())));
    assert!(live(&units[1]) && live(&units[3]), "{units:?}");
}

/// The text after the float has no unit of its own: it is not a new paragraph either, to be set
/// with the settings of its neighbour.
#[test]
fn text_after_a_float_in_its_paragraph_goes_to_the_full_compile() {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.tex"), DOC).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    let s = Session::open(cfg).unwrap();
    let (layout, _) = s.wait_for(Duration::from_secs(120), |e| {
        matches!(e, Event::LayoutUpdate { .. })
    });
    assert!(layout.is_some(), "no layout");
    s.pause_background(true);
    let mut routed = Vec::new();
    for at in ["An ordinary", "Before the figure", "After the figure"] {
        let pos = s.document_text("main.tex").unwrap().find(at).unwrap() + 2;
        let r = s
            .apply_edit(
                "main.tex",
                Edit {
                    start_byte: pos,
                    end_byte: pos,
                    text: "x".into(),
                },
            )
            .unwrap();
        routed.push((r.routed, r.reasons));
    }
    s.close();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(routed[0].0, "fast", "{routed:?}");
    for (routed, reasons) in &routed[1..] {
        assert_eq!(routed, "background");
        assert!(
            reasons.contains(&"SplitParagraph".to_string()),
            "{reasons:?}"
        );
    }
}
