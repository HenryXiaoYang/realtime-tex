//! Documents whose class is in the project: headings, theorems and abstracts it defines, and
//! what is typeset from files that are not sources. Skipped without lualatex.

use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::path::PathBuf;
use std::time::Duration;

struct Doc {
    s: Session,
    root: PathBuf,
    placements: Vec<rtex_core::session::ParagraphPlacement>,
}

impl Drop for Doc {
    fn drop(&mut self) {
        self.s.close();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Opens a project of these files (the first is the main one) and waits for its settled layout.
fn open(name: &str, files: &[(&str, &str)]) -> Option<Doc> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-classes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (file, text) in files {
        std::fs::write(project.join(file), text).unwrap();
    }
    let mut cfg = SessionConfig::new(&project, files[0].0);
    cfg.build_dir = root.join("build");
    // only the live engine answers an edit
    cfg.debounce = Duration::from_secs(600);
    let s = Session::open(cfg).unwrap();
    let settled = |e: &Event| matches!(e, Event::LayoutUpdate { convergence, .. } if *convergence == Convergence::Converged);
    let (ev, seen) = s.wait_for(Duration::from_secs(120), settled);
    let Some(Event::LayoutUpdate { placements, .. }) = ev else {
        panic!("no settled layout: {seen:?}");
    };
    Some(Doc {
        s,
        root,
        placements,
    })
}

impl Doc {
    /// Types `text` before `needle` and expects a live result; whether a pass follows too.
    fn types_live(&self, needle: &str, text: &str) -> bool {
        let at = self.s.document_text("main.tex").unwrap().find(needle);
        let edit = Edit {
            start_byte: at.unwrap(),
            end_byte: at.unwrap(),
            text: text.into(),
        };
        let r = self.s.apply_edit("main.tex", edit).unwrap();
        assert_eq!(r.routed, "fast", "{needle}: {:?}", r.reasons);
        let (ev, seen) = self.s.wait_for(Duration::from_secs(60), |e| match e {
            Event::ParagraphUpdate { edit_id, .. } => *edit_id == r.edit_id,
            // the engine could not prove the unit
            Event::BackgroundScheduled { reasons, .. } => !reasons.is_empty(),
            _ => false,
        });
        let Some(Event::ParagraphUpdate { status, .. }) = ev else {
            panic!("{needle}: {ev:?} {seen:?}");
        };
        assert_eq!(status, "ok", "{needle}");
        !matches!(self.s.convergence(), Some(Convergence::Converged))
    }

    /// How many rows the layout has for the span with `needle`.
    fn rows_of(&self, needle: &str) -> usize {
        let text = self.s.document_text("main.tex").unwrap();
        let spans = self.s.spans("main.tex");
        let span = spans
            .iter()
            .find(|s| text[s.range.clone()].contains(needle));
        let id = span.unwrap().id;
        let placed = self.placements.iter().find(|p| p.par_id == id);
        placed.map_or(0, |p| p.fragments.iter().map(|f| f.baselines.len()).sum())
    }
}

/// A class that stores its abstract and keywords, for `\maketitle` to print as `print` says.
fn class(print: &str) -> String {
    format!(
        "\\ProvidesClass{{stored}}\n\\LoadClass{{article}}\n\
         \\RenewDocumentEnvironment{{abstract}}{{+b}}{{\\gdef\\@abstract{{#1}}}}{{}}\n\
         \\NewDocumentEnvironment{{keywords}}{{+b}}{{\\gdef\\@keywords{{#1}}}}{{}}\n\
         \\renewcommand{{\\maketitle}}{{{print}}}\n"
    )
}

fn with_abstract(name: &str, print: &str, body: &str) -> Option<Doc> {
    let main = format!(
        "\\documentclass{{stored}}\n\\title{{Traffic Flow Optimization}}\n\\author{{A. Author}}\n\
         \\begin{{document}}\n\\begin{{abstract}}\n{body}\\end{{abstract}}\n\\maketitle\n\n\
         Body text.\n\\end{{document}}\n"
    );
    open(name, &[("main.tex", &main), ("stored.cls", &class(print))])
}

#[test]
fn an_abstract_below_a_title_that_has_its_words_is_live() {
    let print = "\\par\\noindent\\@title\\par\\noindent\\@author\\par\\@abstract\\par";
    let body = "We study traffic flow optimization in large cities.\n";
    let Some(d) = with_abstract("title", print, body) else {
        return;
    };
    assert_eq!(d.rows_of("We study"), 1);
    assert!(!d.types_live("large", "very "));
}

#[test]
fn an_abstract_above_keywords_that_repeat_it_is_live() {
    let print = "\\begin{center}\\textbf{Sheet}\\end{center}\\@abstract\\par\
                 \\noindent\\textbf{Keywords:} \\@keywords\\par";
    let body = "Efficient models need a sensitivity analysis.\n\
                \\begin{itemize}\n\\item First, the model.\n\\item Then its analysis.\n\
                \\end{itemize}\n\n\\textbf{Model 1:} \\today.\n\nThe last paragraph.\n\n\
                \\begin{keywords}\nmodels; sensitivity analysis\n\\end{keywords}\n";
    let Some(d) = with_abstract("keywords", print, body) else {
        return;
    };
    assert_eq!(d.rows_of("Efficient"), 5);
    assert!(!d.types_live("need", "still "));
    // the keywords are printed below, where only a pass sets them
    assert!(d.types_live("models;", "traffic "));
}

#[test]
fn run_in_headings_of_a_local_ieeetran_are_live() {
    let find = std::process::Command::new("kpsewhich")
        .arg("IEEEtran.cls")
        .output();
    let path = find.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let Some(class) = path.ok().and_then(|p| std::fs::read_to_string(p).ok()) else {
        eprintln!("SKIP: no IEEEtran.cls");
        return;
    };
    let main = "\\documentclass[journal]{IEEEtran}\n\\begin{document}\n\\section{Method}\n\
                Introductory words.\n\n\\subsubsection{Run-in title}\nBody words.\n\n\
                More words.\n\\end{document}\n";
    let Some(d) = open("ieee", &[("main.tex", main), ("IEEEtran.cls", &class)]) else {
        return;
    };
    d.types_live("Body words", "Live ");
}

#[test]
fn a_theorem_the_class_defines_and_an_appendix_are_live() {
    let class = "\\ProvidesClass{own}\n\\LoadClass{article}\n\\RequirePackage{helper}\n";
    let main = "\\documentclass{own}\n\\begin{document}\nText.\n\n\\begin{Claim}\nIt holds.\n\
                \\end{Claim}\n\n\\begin{appendices}\n\n\\section{Data}\n\nIts source.\n\n\
                \\end{appendices}\n\\end{document}\n";
    let style = "\\newtheorem{Claim}{Claim}\n\\newenvironment{appendices}{\\appendix}{}\n";
    let files = [
        ("main.tex", main),
        ("own.cls", class),
        ("helper.sty", style),
    ];
    let Some(d) = open("theorem", &files) else {
        return;
    };
    d.types_live("holds", "always ");
    d.types_live("source", "only ");
}

#[test]
fn contents_and_listings_belong_to_their_commands() {
    let main = "\\documentclass{article}\n\\usepackage{listings}\n\\begin{document}\n\
                \\tableofcontents\n\n\\section{One}\nText.\n\n\\section{Two}\n\
                \\lstinputlisting{code.py}\n\n\
                \\begin{thebibliography}{9}\n\\bibitem{k} Knuth.\n\\end{thebibliography}\n\
                \\end{document}\n";
    let code = "a = 1\nb = 2\nc = 3\nd = 4\n";
    let Some(d) = open("files", &[("main.tex", main), ("code.py", code)]) else {
        return;
    };
    assert_eq!(d.rows_of("\\lstinputlisting"), 4);
    // the heading and two entries
    assert_eq!(d.rows_of("\\tableofcontents"), 3);
    assert!(d.rows_of("Knuth") > 0);
}
