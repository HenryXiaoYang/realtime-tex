//! Every edit answered `fast` is followed by a live result of its text or by a pass, and the
//! result has the page's colors. Skipped without lualatex.

use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use rtex_dl::{Item, Line};
use std::time::Duration;

struct Doc {
    s: Session,
    root: std::path::PathBuf,
    /// The events up to the first settled layout.
    opened: Vec<Event>,
}

impl Drop for Doc {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn open(name: &str, main: &str) -> Option<Doc> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-results-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    cfg.fast_budget = Duration::from_secs(60); // slow on purpose
    let mut doc = Doc {
        s: Session::open(cfg).unwrap(),
        root,
        opened: Vec::new(),
    };
    doc.opened = doc.until("a settled layout", |e| {
        matches!(
            e,
            Event::LayoutUpdate {
                convergence: Convergence::Converged,
                ..
            }
        )
    });
    Some(doc)
}

impl Doc {
    fn until(&self, what: &str, is: impl Fn(&Event) -> bool) -> Vec<Event> {
        let (ev, mut seen) = self.s.wait_for(Duration::from_secs(120), is);
        assert!(ev.is_some(), "no {what}: {seen:?}");
        seen.extend(ev);
        seen
    }

    /// Inserts `text` before `needle`; the edit's id.
    fn type_before(&self, needle: &str, text: &str) -> u64 {
        let at = self.s.document_text("main.tex").unwrap().find(needle);
        let edit = Edit {
            start_byte: at.unwrap(),
            end_byte: at.unwrap(),
            text: text.into(),
        };
        let r = self.s.apply_edit("main.tex", edit).unwrap();
        assert_eq!(r.routed, "fast", "{:?}", r.reasons);
        r.edit_id
    }
}

#[test]
fn an_edit_during_the_probe_of_its_unit_is_not_lost() {
    // the probe takes long, and is repeated without pictures: the cache holds one of two
    let Some(d) = open(
        "probe",
        "\\documentclass{article}\n\\usepackage{tikz}\n\
         \\newcommand\\heavy{\\begin{tikzpicture}\\foreach \\i in {1,...,1500}{\\draw (0,0)--(\\i/1500,.3);}\\end{tikzpicture}}\n\
         \\begin{document}\nFirst paragraph.\n\nWords \\heavy\\ and then\n\
         \\begin{tikzpicture}\n\\draw (0,0)--(1,.2);\n\\end{tikzpicture}\nmore HERE of it.\n\
         \\end{document}\n",
    ) else {
        return;
    };
    d.type_before("HERE", "a");
    std::thread::sleep(Duration::from_millis(50));
    let last = d.type_before("HERE", "b");
    d.until("result of the last key", |e| {
        matches!(e,
            Event::ParagraphUpdate { edit_id, .. } | Event::BackgroundScheduled { edit_id, .. }
                if *edit_id == last)
    });
}

#[test]
fn an_edit_waits_for_a_pass_when_the_live_engine_does_not_start() {
    let Some(d) = open(
        "no-engine",
        "\\documentclass{article}\n\
         \\directlua{if tex.jobname:find('serve') then os.exit(1) end}\n\
         \\begin{document}\nSome words of text.\n\\end{document}\n",
    ) else {
        return;
    };
    d.type_before("words", "new ");
    d.until("pass", |e| matches!(e, Event::LayoutUpdate { .. }));
}

/// amsart keeps the abstract for `\maketitle`: compiled alone it leaves nothing to show.
#[test]
fn a_unit_that_sets_its_text_aside_waits_for_a_pass() {
    let Some(d) = open(
        "aside",
        "\\documentclass{amsart}\n\\title{T}\n\\begin{document}\n\\begin{abstract}\nSome words of \
         text.\n\\end{abstract}\n\\maketitle\n\nMore.\n\\end{document}\n",
    ) else {
        return;
    };
    let id = d.type_before("words", "new ");
    let seen = d.until("pass", |e| matches!(e, Event::LayoutUpdate { .. }));
    let live = |e: &Event| matches!(e, Event::ParagraphUpdate { edit_id, .. } if *edit_id == id);
    assert!(!seen.iter().any(live), "{seen:?}");
}

/// The color operators among the items of `lines`.
fn colors<'a>(lines: impl IntoIterator<Item = &'a Line>) -> Vec<String> {
    let items = lines.into_iter().flat_map(|l| &l.items);
    items
        .filter_map(|i| match i {
            Item::Color { data, .. } if !data.is_empty() => Some(data.clone()),
            _ => None,
        })
        .collect()
}

/// A live edit in the paragraph of a citation has the colors of the page.
fn a_citation_is_live(name: &str, packages: &str) {
    let main = format!(
        "\\documentclass{{article}}\n{packages}\\pagestyle{{empty}}\n\\begin{{document}}\n\
         As in \\cite{{a}}, here.\n\n\\begin{{thebibliography}}{{9}}\\bibitem{{a}} A book.\n\
         \\end{{thebibliography}}\n\\end{{document}}\n"
    );
    let Some(d) = open(name, &main) else {
        return;
    };
    let page = d.opened.iter().rev().find_map(|e| match e {
        Event::LayoutUpdate { pages_changed, .. } => pages_changed.first(),
        _ => None,
    });
    let on_page = colors(&page.unwrap().dl.lines[..1]);
    assert!(!on_page.is_empty(), "no color on the page");
    let id = d.type_before("here", "right ");
    let seen = d.until(
        "live result",
        |e| matches!(e, Event::ParagraphUpdate { edit_id, .. } if *edit_id == id),
    );
    let Some(Event::ParagraphUpdate { dl, status, .. }) = seen.last() else {
        unreachable!()
    };
    assert_eq!((status.as_str(), colors(&dl.lines)), ("ok", on_page));
}

const HYPERREF: &str = "\\usepackage[colorlinks,citecolor=blue]{hyperref}\n";

#[test]
fn a_citation_keeps_the_color_of_its_link() {
    a_citation_is_live("cite", HYPERREF);
}

/// babel puts hyperref's `\bibcite` in the place of natbib's after the `.aux` is read.
#[test]
fn a_natbib_citation_is_live_with_babel_and_hyperref() {
    let packages =
        format!("\\usepackage[english]{{babel}}\n{HYPERREF}\\usepackage[numbers]{{natbib}}\n");
    a_citation_is_live("natbib", &packages);
}

/// `\\parshape` belongs to the paragraph that has it: not to one typed below it, and not to its
/// own text once it is gone.
#[test]
fn a_shape_set_in_the_source_is_not_kept() {
    let words = "ordinary words that fill the lines ".repeat(5);
    let main = format!(
        "\\documentclass{{article}}\n\\begin{{document}}\n\
         \\parshape 2 0pt 3cm 0pt 3cm {words}\n\nLast one.\n\\end{{document}}\n"
    );
    let Some(d) = open("shape", &main) else {
        return;
    };
    let lines = |id: u64| {
        let seen = d.until(
            "live result",
            |e| matches!(e, Event::ParagraphUpdate { edit_id, .. } if *edit_id == id),
        );
        match seen.last() {
            Some(Event::ParagraphUpdate { dl, .. }) => dl.lines.len(),
            _ => unreachable!(),
        }
    };
    let shaped = lines(d.type_before("ordinary", "more "));
    assert!(shaped > 4, "{shaped}");
    assert_eq!(lines(d.type_before("Last", &format!("{words}\n\n"))), 3);
    let edit = Edit {
        start_byte: main.find("\\parshape").unwrap(),
        end_byte: main.find("ordinary").unwrap(),
        text: String::new(),
    };
    let r = d.s.apply_edit("main.tex", edit).unwrap();
    assert_eq!(lines(r.edit_id), 3);
}

/// How many lines of a new paragraph beside a wrapfig figure are short is known after a pass only.
#[test]
fn a_new_paragraph_beside_a_figure_waits() {
    let words = "ordinary words that fill the lines ".repeat(5);
    let main = format!(
        "\\documentclass{{article}}\n\\IfFileExists{{wrapfig.sty}}{{\\usepackage{{wrapfig}}}}{{}}\n\
         \\begin{{document}}\nBefore it, {words}.\n\n\
         \\begin{{wrapfigure}}{{r}}{{0.5\\textwidth}}\n\\rule{{3cm}}{{5cm}}\n\\end{{wrapfigure}}\n\n\
         First, {words}.\n\nSecond, {words}.\n\nAfter it, {words}{words}{words}{words}.\n\n\
         Plain, {words}.\n\nLast, {words}.\n\\end{{document}}\n"
    );
    let Some(d) = open("wrapfig", &main) else {
        return;
    };
    if std::fs::read_to_string(d.root.join("build/bg/main.log"))
        .is_ok_and(|l| l.contains("wrapfigure undefined"))
    {
        eprintln!("SKIP: no wrapfig.sty");
        return;
    }
    let route = |needle: &str, text: &str| {
        let at = main.find(needle).unwrap();
        let edit = Edit {
            start_byte: at,
            end_byte: at,
            text: text.into(),
        };
        let r = d.s.apply_edit("main.tex", edit).unwrap();
        (r.routed, r.reasons)
    };
    // from the end, so that the places in `main` stay right
    assert_eq!(route("Last,", "New one.\n\n").0, "fast");
    for needle in ["Second,", "First,"] {
        let (routed, reasons) = route(needle, "New one.\n\n");
        assert_eq!(routed, "background", "{needle} {reasons:?}");
        assert!(
            reasons.iter().any(|r| r.contains("parshape")),
            "{reasons:?}"
        );
    }
}
