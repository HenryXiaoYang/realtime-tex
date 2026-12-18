//! Colour on page lists (plugin #54): a host draws a page's `other` items, then its lines, and
//! may draw a line alone; every line must still get the colour the PDF gives it, also after a
//! scoped `\color` whose pop lands between lines, and on a page after a break. Skipped without
//! lualatex.

use rtex_core::capture::run_capture_with;
use rtex_core::texlive::TexLive;
use rtex_dl::Item;

const DOC: &str = r#"\documentclass{article}
\usepackage{xcolor}
\pagestyle{empty}
\begin{document}
\color[HTML]{192F3E}
{\noindent\color[HTML]{475F70}Label\par}
\noindent Body A.\par
\newpage
\noindent Body B.\par
\end{document}
"#;

/// Apply `items`' colour records to `stack` (stack 0, as hosts do); returns the colour of the
/// first glyph, if any.
fn paint(stack: &mut Vec<String>, items: &[Item]) -> Option<String> {
    let mut first = None;
    for it in items {
        match it {
            Item::Glyph { .. } if first.is_none() => {
                first = Some(stack.last().cloned().unwrap_or_else(|| "black".into()))
            }
            Item::Color {
                stack: 0,
                cmd,
                data,
            } => match cmd {
                Some(0) => match stack.last_mut() {
                    Some(top) => *top = data.clone(),
                    None => stack.push(data.clone()),
                },
                Some(1) => stack.push(data.clone()),
                Some(2) => {
                    stack.pop();
                }
                _ => {}
            },
            _ => {}
        }
    }
    first
}

#[test]
fn lines_keep_the_colour_in_force_across_groups_and_pages() {
    let Ok(tl) = TexLive::discover() else {
        eprintln!("SKIP: no lualatex");
        return;
    };
    let root = std::env::temp_dir().join(format!("rtex-colors-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.tex"), DOC).unwrap();
    let cap =
        run_capture_with(&tl, &project, "main.tex", &root.join("out"), true, "", None).unwrap();
    // (page, first character of the line) -> colour, drawn after `other` and drawn alone
    let mut seen = Vec::new();
    for page in 1..=2 {
        let dl = cap.page(page).unwrap();
        let mut after_other = Vec::new();
        paint(&mut after_other, &dl.other);
        for line in &dl.lines {
            let Some(Item::Glyph { char, .. }) =
                line.items.iter().find(|i| matches!(i, Item::Glyph { .. }))
            else {
                continue;
            };
            let mut s = after_other.clone();
            let drawn = paint(&mut s, &line.items).unwrap();
            assert_eq!(
                s, after_other,
                "page {page}: a line changed the stack after it"
            );
            let alone = paint(&mut Vec::new(), &line.items).unwrap();
            assert_eq!(drawn, alone, "page {page}: line drawn alone");
            seen.push((page, char::from_u32(*char as u32).unwrap(), drawn));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    let firsts: Vec<(i64, char)> = seen.iter().map(|(p, c, _)| (*p, *c)).collect();
    assert_eq!(firsts, [(1, 'L'), (1, 'B'), (2, 'B')], "{seen:?}");
    // \color[HTML]{475F70} and {192F3E} in xcolor's rgb operators
    assert!(
        seen[0].2.starts_with("0.27843 0.37256 0.43922 rg"),
        "{seen:?}"
    );
    for (_, _, c) in &seen[1..] {
        assert!(c.starts_with("0.09804 0.18431 0.24315 rg"), "{seen:?}");
    }
}
