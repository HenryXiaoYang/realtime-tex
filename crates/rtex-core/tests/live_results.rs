//! Every edit answered `fast` is followed by a live result of its text or by a pass. Skipped
//! without lualatex.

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
    let doc = Doc {
        s: Session::open(cfg).unwrap(),
        root,
    };
    doc.until("a settled layout", |e| {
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
