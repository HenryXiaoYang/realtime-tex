//! A pass whose LaTeX loops ends when its text is corrected or its session closes (#89), and a
//! run of several passes shows the first one (#88). Skipped without lualatex.

use rtex_core::{Convergence, Event, Session, SessionConfig};
use std::time::{Duration, Instant};

const GOOD: &str = "\\documentclass{article}\n\\begin{document}\nHello world.\n\\end{document}\n";

fn open(name: &str, main: &str) -> Option<Session> {
    if rtex_core::texlive::TexLive::discover().is_err() {
        eprintln!("SKIP: no lualatex");
        return None;
    }
    let root = std::env::temp_dir().join(format!("rtex-stopped-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.tex"), main).unwrap();
    let mut cfg = SessionConfig::new(&project, "main.tex");
    cfg.build_dir = root.join("build");
    cfg.debounce = Duration::from_millis(50);
    Some(Session::open(cfg).unwrap())
}

/// The convergence of every layout up to the one that settles.
fn layouts_until_settled(s: &Session) -> Vec<Convergence> {
    let mut seen = Vec::new();
    while seen.last() != Some(&Convergence::Converged) {
        let (ev, _) = s.wait_for(Duration::from_secs(120), |e| {
            matches!(e, Event::LayoutUpdate { .. })
        });
        let Some(Event::LayoutUpdate { convergence, .. }) = ev else {
            panic!("no settled layout: {seen:?}");
        };
        seen.push(convergence);
    }
    seen
}

/// Sets a text that loops and waits until its pass is under way.
fn loop_forever(s: &Session) {
    let looping = GOOD.replace("world", "\\def\\x{\\x}\\x");
    s.set_document("main.tex", &looping).unwrap();
    std::thread::sleep(Duration::from_secs(1));
}

#[test]
fn a_corrected_text_does_not_wait_for_the_loop_before_it() {
    let Some(s) = open("corrected", GOOD) else {
        return;
    };
    layouts_until_settled(&s);
    loop_forever(&s);
    s.set_document("main.tex", GOOD).unwrap();
    // far less than `pass_timeout`, and the loop is not reported: its text is gone
    assert_eq!(layouts_until_settled(&s), [Convergence::Converged]);
}

#[test]
fn closing_a_session_stops_a_looping_pass() {
    let Some(s) = open("closed", GOOD) else {
        return;
    };
    layouts_until_settled(&s);
    loop_forever(&s);
    let t0 = Instant::now();
    s.close();
    // `close` waits for the TeX processes: it returns only once the loop is gone
    assert!(t0.elapsed() < Duration::from_secs(60));
}

#[test]
fn the_first_of_several_passes_is_shown_while_the_next_runs() {
    let main = GOOD.replace(
        "Hello",
        "\\directlua{os.sleep(1)}\\tableofcontents\\section{One} Hello",
    );
    let Some(s) = open("provisional", &main) else {
        return;
    };
    let seen = layouts_until_settled(&s);
    let Convergence::Converging { pass: 1, reasons } = &seen[0] else {
        panic!("{seen:?}");
    };
    assert_eq!(reasons, &["another pass is running"]);
}
