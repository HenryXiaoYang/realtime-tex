//! `rtex serve`: JSON-lines front end to a Session for scripted hosts and tests.
//! Commands on stdin (one JSON object per line); events and replies on stdout.

use anyhow::Result;
use rtex_core::{Edit, Session, SessionConfig};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Optional overrides for the session's live-compile and pass timeouts, in milliseconds.
/// `None` keeps the `SessionConfig` default.
#[derive(Debug, Default, Clone, Copy)]
pub struct Timeouts {
    pub compile_ms: Option<u64>,
    pub pass_ms: Option<u64>,
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    project: PathBuf,
    main: String,
    build: Option<PathBuf>,
    fast_budget_ms: u64,
    eligibility: &str,
    math_owner_attribute: Option<u16>,
    timeouts: Timeouts,
    picture_cache: bool,
    restore_layout: bool,
    debug_dir: Option<PathBuf>,
) -> Result<()> {
    let mut cfg = SessionConfig::new(project, main);
    cfg.fast_budget = std::time::Duration::from_millis(fast_budget_ms);
    if let Some(ms) = timeouts.compile_ms {
        cfg.compile_timeout = Duration::from_millis(ms);
    }
    if let Some(ms) = timeouts.pass_ms {
        cfg.pass_timeout = Duration::from_millis(ms);
    }
    cfg.picture_cache = picture_cache;
    cfg.restore_layout = restore_layout;
    cfg.math_owner_attribute = math_owner_attribute;
    if debug_dir.is_some() {
        cfg.debug_dir = debug_dir;
    }
    cfg.eligibility = rtex_core::session::EligibilityMode::parse(eligibility)
        .ok_or_else(|| anyhow::anyhow!("--eligibility: probe or allowlist, not {eligibility:?}"))?;
    if let Some(b) = build {
        cfg.build_dir = b;
    }
    let session = Session::open(cfg)?;
    let stdout = std::io::stdout();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    // event pump
    let session = std::sync::Arc::new(session);
    {
        let s = session.clone();
        let tx = tx.clone();
        std::thread::spawn(move || loop {
            for e in s.poll(Duration::from_millis(100)) {
                if tx.send(serde_json::to_string(&e).unwrap()).is_err() {
                    return;
                }
            }
        });
    }
    // writer
    std::thread::spawn(move || {
        let mut out = stdout.lock();
        for line in rx {
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
    });
    let done = run_commands(&session, &tx);
    // a TeX run still under way would go on without us
    session.close();
    done
}

/// Runs the commands on stdin until `quit` or its end.
fn run_commands(session: &Session, tx: &std::sync::mpsc::Sender<String>) -> Result<()> {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                tx.send(
                    serde_json::json!({"reply": "error", "message": format!("bad json: {e}")})
                        .to_string(),
                )
                .ok();
                continue;
            }
        };
        let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
        let reply = match cmd {
            "edit" => edit_command(session, &v),
            "set_document" => {
                let path = v
                    .get("path")
                    .and_then(|p| p.as_str())
                    .unwrap_or("main.tex")
                    .to_string();
                let text = v
                    .get("text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                match session.set_document(&path, &text) {
                    Ok(r) => serde_json::json!({"reply": "set_document", "result": r}),
                    Err(e) => serde_json::json!({"reply": "error", "message": e.to_string()}),
                }
            }
            "spans" => {
                let path = v
                    .get("path")
                    .and_then(|p| p.as_str())
                    .unwrap_or("main.tex")
                    .to_string();
                serde_json::json!({"reply": "spans", "spans": session.spans(&path)})
            }
            "units" => {
                serde_json::json!({"reply": "units", "units": session.layout_units()})
            }
            "status" => {
                serde_json::json!({"reply": "status", "versions": session.versions(), "convergence": session.convergence()})
            }
            "request_layout" => {
                session.request_layout();
                serde_json::json!({"reply": "request_layout"})
            }
            "export_pdf" => {
                let out = v
                    .get("out")
                    .and_then(|p| p.as_str())
                    .unwrap_or("out.pdf")
                    .to_string();
                serde_json::json!({"reply": "export_pdf", "job_id": session.export_pdf(out)})
            }
            "quit" => break,
            other => {
                serde_json::json!({"reply": "error", "message": format!("unknown cmd {other}")})
            }
        };
        tx.send(reply.to_string()).ok();
    }
    Ok(())
}

/// The `edit` command: byte offsets `start` and `end` (0 when absent) and the `text` that
/// replaces them, applied to `path`.
fn edit_command(session: &Session, v: &serde_json::Value) -> serde_json::Value {
    let path = v
        .get("path")
        .and_then(|p| p.as_str())
        .unwrap_or("main.tex")
        .to_string();
    // a missing offset is 0; a negative or fractional one is an error, not 0
    let offset = |k: &str| match v.get(k) {
        None => Ok(0),
        Some(x) => x
            .as_u64()
            .map(|n| n as usize)
            .ok_or_else(|| anyhow::anyhow!("bad {k} offset {x}")),
    };
    let edit = offset("start").and_then(|start_byte| {
        Ok(Edit {
            start_byte,
            end_byte: offset("end")?,
            text: v
                .get("text")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        })
    });
    match edit.and_then(|edit| session.apply_edit(&path, edit)) {
        Ok(r) => serde_json::json!({"reply": "edit", "result": r}),
        Err(e) => serde_json::json!({"reply": "error", "message": e.to_string()}),
    }
}

/// `rtex edit`: open a session, wait for the first layout, apply one edit, print the paragraph
/// update (or the background routing) and exit.
pub fn edit_once(
    project: PathBuf,
    main: String,
    byte: Option<usize>,
    find: Option<String>,
    text: String,
    wait_s: u64,
) -> Result<()> {
    let mut cfg = SessionConfig::new(project, main.clone());
    // the first layout this waits for must come from a pass, not from the saved one
    cfg.restore_layout = false;
    let session = Session::open(cfg)?;
    let (first, _) = session.wait_for(Duration::from_secs(wait_s), |e| {
        matches!(e, rtex_core::Event::LayoutUpdate { .. })
    });
    if let Some(rtex_core::Event::LayoutUpdate {
        versions,
        convergence,
        pages_total,
        eligible_paragraphs,
        wall_ms,
        ..
    }) = &first
    {
        println!(
            "layout v{} ({} pages, {} eligible paragraphs, {:?}) in {} ms",
            versions.layout_version,
            pages_total,
            eligible_paragraphs.len(),
            convergence,
            wall_ms
        );
    } else {
        anyhow::bail!("no layout within {wait_s}s");
    }
    let doc = session.document_text(&main).unwrap();
    let pos = match (byte, &find) {
        (Some(b), _) => b,
        (None, Some(f)) => {
            doc.find(f.as_str())
                .ok_or_else(|| anyhow::anyhow!("pattern not found"))?
                + f.len()
        }
        _ => anyhow::bail!("need --byte or --find"),
    };
    let t0 = std::time::Instant::now();
    let r = session.apply_edit(
        &main,
        Edit {
            start_byte: pos,
            end_byte: pos,
            text,
        },
    )?;
    println!(
        "edit {} rev {} routed {} {:?}",
        r.edit_id, r.source_revision, r.routed, r.reasons
    );
    if r.routed == "fast" {
        let (ev, _) = session.wait_for(Duration::from_secs(wait_s), |e| {
            matches!(e, rtex_core::Event::ParagraphUpdate { .. })
        });
        match ev {
            Some(rtex_core::Event::ParagraphUpdate {
                par_id,
                status,
                fragments,
                pagination_stale,
                context_stale,
                dl,
                timing,
                diagnostics,
                ..
            }) => {
                println!("paragraph {:?} {} in {:.3} ms (tex {:.3}, traverse {:.3}, pack {:.3}); {} lines, {} glyphs, {} fragments, pagination_stale={} context_stale={} host wall {:.3} ms",
                    par_id, status, timing.total_us as f64 / 1e3, timing.tex_us as f64 / 1e3, timing.traverse_us as f64 / 1e3, timing.pack_us as f64 / 1e3,
                    dl.lines.len(), dl.glyph_count(), fragments.len(), pagination_stale, context_stale, t0.elapsed().as_secs_f64() * 1e3);
                for f in &fragments {
                    println!(
                        "  fragment page {} lines {}..{} x={} baselines={:?}",
                        f.page,
                        f.first_line,
                        f.last_line,
                        f.x,
                        &f.baselines[..f.baselines.len().min(4)]
                    );
                }
                for d in diagnostics {
                    println!("  diag: {} line {:?}", d.message, d.line);
                }
            }
            _ => println!("no paragraph update within {wait_s}s"),
        }
    }
    session.close();
    Ok(())
}
