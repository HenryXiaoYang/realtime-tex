//! Exit statuses scripts rely on: `rtex doctor` with a wrong `RTEX_TEXDIR`, `rtex export` of
//! documents that fail. The export test is skipped without lualatex.

use std::path::Path;
use std::process::{Command, Output};

fn rtex() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rtex"))
}

#[test]
fn doctor_rejects_a_wrong_texdir() {
    let o = rtex()
        .arg("doctor")
        .env("RTEX_TEXDIR", "no-such-folder")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("RTEX_TEXDIR=no-such-folder"), "{out}");

    // relative to the current directory, and reported as an absolute path
    let o = rtex()
        .arg("doctor")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("RTEX_TEXDIR", "../../tex")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_ne!(o.status.code(), Some(1), "{out}");
    assert!(!out.contains(".."), "{out}");
}

#[test]
fn export_fails_when_the_document_does() {
    if let Err(e) = rtex_core::texlive::find_lualatex() {
        eprintln!("SKIP: {e}");
        return;
    }
    let root = std::env::temp_dir().join(format!("rtex-exit-codes-{}", std::process::id()));
    let export = |name: &str, class: &str, body: &str, out: &Path| -> Output {
        let project = root.join(name);
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("main.tex"),
            format!("\\documentclass{{{class}}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n"),
        )
        .unwrap();
        rtex()
            .args(["export", "--project"])
            .arg(&project)
            .arg("--out")
            .arg(out)
            .output()
            .unwrap()
    };

    let ok = export("ok", "article", "Fine.", &root.join("ok.pdf"));
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");

    let failed = export("failed", "nosuchclass", "Text.", &root.join("failed.pdf"));
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");

    // no PDF this time: the one of the export before it is not written instead
    let out = root.join("ok-then-failed.pdf");
    let failed = export("ok", "nosuchclass", "Text.", &out);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let stdout = String::from_utf8_lossy(&failed.stdout);
    assert!(stdout.contains("status Failed"), "{stdout}");
    assert!(!out.exists());

    // LaTeX stops after a page, which leaves an unreadable PDF: the good one stays
    let out = root.join("ok.pdf");
    let good = std::fs::read(&out).unwrap();
    let body = "Text.\\newpage\\input{nosuchfile}";
    let failed = export("stopped", "article", body, &out);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let stdout = String::from_utf8_lossy(&failed.stdout);
    assert!(stdout.contains("status Failed"), "{stdout}");
    assert!(std::fs::read(&out).unwrap() == good);

    // LaTeX errors: the PDF is written all the same
    let out = root.join("errors.pdf");
    let errors = export("errors", "article", "A \\nosuchmacro here.", &out);
    assert_eq!(errors.status.code(), Some(1), "{errors:?}");
    assert!(out.is_file());

    // the document compiles, but the PDF cannot be written: `out` is a folder
    let unwritable = export("unwritable", "article", "Fine.", &root);
    assert_eq!(unwritable.status.code(), Some(1), "{unwritable:?}");

    let _ = std::fs::remove_dir_all(&root);
}
