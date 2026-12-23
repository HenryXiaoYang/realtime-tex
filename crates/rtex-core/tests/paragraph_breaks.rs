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
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n"),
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
