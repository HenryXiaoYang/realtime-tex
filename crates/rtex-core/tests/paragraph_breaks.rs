//! Edits that make, move or take away paragraph breaks: which of them wait for a pass, and what
//! they do to the units around them. Skipped without lualatex.

use rtex_core::session::EditResult;
use rtex_core::{Convergence, Edit, Event, Session, SessionConfig};
use std::time::Duration;

struct Doc {
    s: Session,
    root: std::path::PathBuf,
}

impl Drop for Doc {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn open(name: &str, body: &str) -> Option<Doc> {
    open_with(name, "", body)
}

fn open_with(name: &str, preamble: &str, body: &str) -> Option<Doc> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-breaks-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("main.tex"),
        format!(
            "\\documentclass{{article}}\n{preamble}\\begin{{document}}\n{body}\\end{{document}}\n"
        ),
    )
    .unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    let doc = Doc {
        s: Session::open(cfg).unwrap(),
        root,
    };
    doc.settled();
    Some(doc)
}

impl Doc {
    /// Waits for a settled layout; the events before it.
    fn settled(&self) -> Vec<Event> {
        let (ev, before) = self.s.wait_for(Duration::from_secs(120), |e| {
            matches!(
                e,
                Event::LayoutUpdate {
                    convergence: Convergence::Converged,
                    ..
                }
            )
        });
        assert!(ev.is_some(), "no settled layout: {before:?}");
        before
    }

    /// Inserts `text` after `needle`.
    fn insert(&self, needle: &str, text: &str) -> EditResult {
        let doc = self.s.document_text("main.tex").unwrap();
        let at = doc.find(needle).unwrap() + needle.len();
        self.edit(at, at, text)
    }

    fn edit(&self, start_byte: usize, end_byte: usize, text: &str) -> EditResult {
        let text = text.into();
        let edit = Edit {
            start_byte,
            end_byte,
            text,
        };
        self.s.apply_edit("main.tex", edit).unwrap()
    }

    /// The live result of an edit: its status, and whether its place is a guess.
    fn update(&self, edit_id: u64) -> (String, bool) {
        let (ev, seen) = self.s.wait_for(
            Duration::from_secs(60),
            |e| matches!(e, Event::ParagraphUpdate { edit_id: id, status, .. } if *id == edit_id && status != "removed"),
        );
        let Some(Event::ParagraphUpdate {
            status, fragments, ..
        }) = ev
        else {
            panic!("no update: {seen:?}")
        };
        (status, fragments.iter().any(|f| f.approximate))
    }
}

const TWO: &str = "First paragraph of the text.\n\nSecond paragraph of the text.\n";

#[test]
fn more_blank_lines_between_paragraphs_change_nothing() {
    let Some(d) = open("blank", TWO) else { return };
    // the two Enters that begin a new paragraph: the first is an edit of the paragraph's span
    let r = d.insert("First paragraph of the text.", "\n");
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let r = d.insert("First paragraph of the text.\n", "\n");
    assert_eq!(r.reasons, ["unchanged"]);
    let (pass, _) = d.s.wait_for(Duration::from_millis(1500), |e| {
        matches!(
            e,
            Event::LayoutUpdate { .. } | Event::BackgroundScheduled { .. }
        )
    });
    assert!(pass.is_none(), "{pass:?}");
    // the paragraph typed there is live at once
    let r = d.insert("First paragraph of the text.\n\n", "New");
    assert_eq!((r.routed.as_str(), r.outcome.added.len()), ("fast", 1));
    assert_eq!(d.update(r.edit_id).0, "ok");
    d.settled();
    // blank lines go as they come, except the last one, which joins the paragraphs
    assert_eq!(d.insert("New\n", "\n").reasons, ["unchanged"]);
    let end = d.s.document_text("main.tex").unwrap().find("New").unwrap() + 3;
    assert_eq!(d.edit(end + 1, end + 2, "").reasons, ["unchanged"]);
    let r = d.edit(end + 1, end + 2, "");
    assert_eq!(r.outcome.removed.len(), 1, "{:?}", r.outcome);
}

/// Is the edit left to a pass that starts by itself?
fn waits_for_a_pass(d: &Doc, r: &EditResult) {
    assert_eq!(r.routed, "background");
    assert_ne!(r.reasons, ["unchanged"]);
    d.settled();
}

#[test]
fn blank_lines_that_are_printed_are_a_change() {
    let listing = "{\\small\n\\begin{code}\n} else {\n\n\nlast;\n\\end{code}\n}\n\nText.\n";
    let preamble = "\\usepackage{listings}\n\\lstnewenvironment{code}{}{}\n";
    let Some(d) = open_with("printed", preamble, listing) else {
        return;
    };
    waits_for_a_pass(&d, &d.insert("else {\n", "\n"));
    // a file the host opened that the document does not read as text
    d.s.set_document("code.py", "a\n\n\nb\n").unwrap();
    d.settled();
    waits_for_a_pass(&d, &d.s.set_document("code.py", "a\n\n\n\nb\n").unwrap());
}

#[test]
fn a_taller_unit_with_as_many_rows_asks_for_a_pass() {
    // the longer line above the display gets \abovedisplayskip, not \abovedisplayshortskip
    let body = "Few words\n\\begin{equation}\na=b\n\\end{equation}\nafter it.\n\nLast.\n";
    let Some(d) = open("taller", body) else {
        return;
    };
    let r = d.insert("Few words", " and then a longer line");
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    let seen = d.settled();
    let stale = seen.iter().find_map(|e| match e {
        Event::ParagraphUpdate {
            pagination_stale, ..
        } => Some(*pagination_stale),
        _ => None,
    });
    assert_eq!(stale, Some(true), "{seen:?}");
}

#[test]
fn an_environment_being_typed_keeps_the_units_after_it() {
    let Some(d) = open("env", TWO) else { return };
    // hold the passes: what is live must come from the layout before the environment
    d.s.pause_background(true);
    let mut before = "First paragraph of the text.".to_string();
    for c in "\n\n\\begin{quote}\nQuoted.\n\nMore".chars() {
        let r = d.insert(&before, &c.to_string());
        assert!(r.outcome.removed.is_empty(), "{c:?}: {:?}", r.outcome);
        before.push(c);
        if before.ends_with("\n\nM") {
            // no unit around has the environment's margins to lend
            assert_eq!(r.reasons, ["UnbalancedEnvironment"]);
        }
    }
    let r = d.insert(&before, "\n\\end{quote}");
    assert_eq!((r.routed.as_str(), r.outcome.added.len()), ("fast", 0));
    let r = d.insert("Second", " edited");
    assert_eq!(r.routed, "fast", "{:?}", r.reasons);
    assert_eq!(d.update(r.edit_id), ("ok".to_string(), false));
}

#[test]
fn a_blank_line_after_an_environment_reaches_the_pages() {
    let list = "\\begin{itemize}\n\\item a\n\\end{itemize}\nText after the list.\n";
    let Some(d) = open("after-env", list) else {
        return;
    };
    // the text after the list is a paragraph of its own from here on: it gets an indent
    d.insert("\\end{itemize}", "\n");
    let (ev, _) = d.s.wait_for(Duration::from_secs(20), |e| {
        matches!(e, Event::LayoutUpdate { .. })
    });
    let Some(Event::LayoutUpdate { pages_changed, .. }) = ev else {
        panic!("no pass")
    };
    assert_eq!(pages_changed.len(), 1);
}
