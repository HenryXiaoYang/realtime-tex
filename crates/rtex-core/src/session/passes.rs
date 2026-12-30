//! The background thread: debounced full passes with the capture and the picture cache, each
//! delivered as a layout (`pass_deliver`), from a standby engine when one is ready
//! (`pass_standby`); exports (`export`) run on the same thread.

use super::export::*;
use super::pass_deliver::*;
use super::pass_standby::*;
use super::state::*;
use crate::background::{run_pass_with_runner, snapshot_dir, write_snapshot};
use crate::capture::StopCheck;
use crate::document::Revision;
use crate::layout::SnapshotSpan;
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn background_thread(s: Arc<Shared>) {
    prepare_standby(&s);
    restore_saved_layout(&s);
    while let Ok(cmd) = s.bg_signal.1.recv() {
        match cmd {
            BgCmd::Quit => break,
            BgCmd::Export(job, out) => run_export(&s, job, out),
            BgCmd::Pass => {
                if s.bg_paused.load(Ordering::SeqCst) {
                    s.bg_pending_while_paused.store(true, Ordering::SeqCst);
                    continue;
                }
                // the first pass runs at once; later ones are debounced (drain Pass commands until quiet)
                let debounce = if !s.first_pass_done.load(Ordering::SeqCst) {
                    Duration::from_millis(1)
                } else {
                    s.cfg.debounce
                };
                loop {
                    match s.bg_signal.1.recv_timeout(debounce) {
                        Ok(BgCmd::Pass) => continue,
                        Ok(BgCmd::Quit) => return,
                        Ok(BgCmd::Export(job, out)) => {
                            run_export(&s, job, out);
                            continue;
                        }
                        Err(_) => break,
                    }
                }
                if s.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                run_background_pass(&s);
                prepare_standby(&s);
            }
        }
    }
    if let Some(w) = s.standby.lock().take() {
        w.kill();
    }
}

pub(super) fn snapshot(s: &Shared) -> (BTreeMap<String, String>, Vec<SnapshotSpan>, Revision) {
    let files = s.files.lock();
    let rev = s.source_revision.load(Ordering::SeqCst);
    let policy = s.policy.lock();
    let inputted = s.inputted.lock();
    let mut texts = BTreeMap::new();
    let mut spans = Vec::new();
    for (name, fb) in files.iter() {
        texts.insert(name.clone(), fb.text.clone());
        spans.extend(crate::layout::snapshot_spans_of(
            fb,
            name,
            &policy,
            inputted.contains(name),
        ));
    }
    (texts, spans, rev)
}

pub(super) fn run_background_pass(s: &Shared) {
    s.bg_running.store(true, Ordering::SeqCst);
    run_background_pass_inner(s);
    s.bg_running.store(false, Ordering::SeqCst);
}

/// A pass of a multi-pass run that took long enough to be worth showing before the run is
/// stable (TikZ-heavy documents: 45 s per pass, three passes to converge).
pub(super) const PROVISIONAL_LAYOUT_AFTER: Duration = Duration::from_secs(2);

/// `Shared::pass_patience` before any pass has shown how long one takes.
pub(super) const FIRST_PASS_PATIENCE: Duration = Duration::from_secs(30);

/// The patience after a pass that took `wall`.
fn patience_after(wall: Duration) -> Duration {
    (wall * 3).max(Duration::from_secs(5))
}

/// Why a lualatex of this session that has run for `ran` is to be stopped, if it is.
pub(super) fn stop_reason(s: &Shared, ran: Duration) -> Option<String> {
    if s.shutdown.load(Ordering::SeqCst) {
        return Some("the session was closed".into());
    }
    let limit = s.cfg.pass_timeout;
    (ran >= limit).then(|| {
        format!(
            "it reached the time limit of a pass, {} s (does the document loop forever?)",
            limit.as_secs_f64()
        )
    })
}

pub(super) fn run_background_pass_inner(s: &Shared) {
    let t0 = Instant::now();
    let (texts, spans, rev) = snapshot(s);
    let snap_dir = snapshot_dir(&s.cfg.build_dir);
    // a pass that cannot run is still a layout result: hosts see compile = Failed instead of a
    // pass that never ends
    let failed = |msg: String| layout_failed(s, t0, rev, msg);
    if let Err(e) = write_snapshot(&s.cfg.project_root, &texts, &s.cfg.main_file, &snap_dir) {
        failed(format!("snapshot: {e}"));
        return;
    }
    let out_dir = s.cfg.build_dir.join("bg");
    let unit_envs = s.policy.lock().unit_envs_env();
    // picture cache: pictures whose source and surroundings are unchanged come from an earlier
    // pass's PDF; the manifest is refreshed before every pass of the run (a pass's own
    // drawings serve the next one)
    let _ = std::fs::create_dir_all(&out_dir);
    let pics = cacheable_pictures(s, &texts);
    let pic_cache =
        std::sync::Mutex::new(crate::piccache::PicCache::open(&out_dir.join("pic-cache")));
    // written into the directory of the pass about to run (the capture reads it from there)
    let refresh_manifest = |dir: &Path| {
        let manifest = dir.join("pic-manifest.json");
        if pics.is_empty() {
            let _ = std::fs::remove_file(&manifest);
            return;
        }
        if let Err(e) = pic_cache.lock().unwrap().write_manifest(&pics, &manifest) {
            log::warn!("picture cache manifest: {e:#}");
        }
    };
    let absorb = |cap: &crate::capture::CaptureResult| {
        if pics.is_empty() {
            return;
        }
        if let Err(e) = pic_cache.lock().unwrap().absorb(
            &pics,
            &cap.json.recorded_pics(),
            &cap.json.pic_mismatch,
            &cap.pdf,
        ) {
            log::warn!("picture cache: {e:#}");
        }
    };
    // the aux family every pass of this run starts from
    let aux_dir = last_pass_dir(s).unwrap_or_else(|| pass_dir(s, 0));
    // before a pass runs in its directory: the previous pass's aux family and the manifest
    let prepare_dir = |dir: &Path| {
        if let Some(from) = last_pass_dir(s) {
            if let Err(e) = crate::background::copy_aux_family(&from, dir) {
                log::warn!("aux family: {e:#}");
            }
        }
        refresh_manifest(dir);
    };
    let finished = |cap: &crate::capture::CaptureResult| {
        *s.last_pass_dir.lock() = Some(cap.out_dir.clone());
        *s.pass_patience.lock() = patience_after(cap.wall);
    };
    let edited_since = || s.source_revision.load(Ordering::SeqCst) > rev;
    let stop = |ran: Duration| {
        stop_reason(s, ran).or_else(|| {
            (edited_since() && ran >= *s.pass_patience.lock())
                .then(|| "its text has been edited since".into())
        })
    };
    let spans_for_provisional = spans.clone();
    let mut pass_started = Instant::now();
    let mut on_pass = |cap: &crate::capture::CaptureResult, pass: u32| {
        // edited since: settling the old text would only delay the run of the new one, which
        // starts from this pass's aux files; this pass is delivered as `Stale`
        if edited_since() {
            return false;
        }
        // the host sees the provisional layout before the cache absorbs the pass's pictures
        // (a PDF round trip)
        if pass_started.elapsed() >= PROVISIONAL_LAYOUT_AFTER
            && deliver_layout(
                s,
                t0,
                cap,
                Origin::Pass {
                    passes: pass,
                    aux_stable: false,
                    provisional: true,
                    bib_error: None,
                },
                spans_for_provisional.clone(),
                rev,
            )
        {
            save_restore(s, cap, &texts, pass, true);
        }
        absorb(cap);
        pass_started = Instant::now();
        true
    };
    let result = if s.cfg.warm_background {
        // Every pass of the loop runs in a standby engine: the one prepared while the user
        // typed, then the one started when the previous pass was released (its preamble loads
        // while the body is typeset). Two snapshot directories alternate so a loading standby
        // never rewrites the files a running one reads.
        let pre_hash = texts
            .get(&s.cfg.main_file)
            .and_then(|t| crate::split_preamble(t))
            .map(|(p, _)| crate::document::hash_str(p));
        let mut runner = |_pass: u32| -> Result<crate::capture::CaptureResult> {
            standby_pass(
                s,
                pre_hash,
                &texts,
                &unit_envs,
                &prepare_dir,
                &finished,
                &stop,
            )
        };
        run_pass_with_runner(
            crate::background::PassPlan {
                tl: &s.tl,
                snapshot_dir: &standby_dir(s, 0),
                main: &s.cfg.main_file,
                aux_dir: &aux_dir,
                max_passes: s.cfg.max_passes,
                bib: s.cfg.bib_tool,
                biber_ran_on: &s.biber_ran_on,
            },
            &mut runner,
            &mut on_pass,
        )
    } else {
        // plain passes: a fresh lualatex per pass in pass-0 (sequential, so one directory)
        let dir = pass_dir(s, 0);
        let mut runner = |_pass: u32| -> Result<crate::capture::CaptureResult> {
            plain_pass(
                s,
                &dir,
                &snap_dir,
                &unit_envs,
                &prepare_dir,
                &finished,
                &stop,
            )
        };
        run_pass_with_runner(
            crate::background::PassPlan {
                tl: &s.tl,
                snapshot_dir: &snap_dir,
                main: &s.cfg.main_file,
                aux_dir: &aux_dir,
                max_passes: s.cfg.max_passes,
                bib: s.cfg.bib_tool,
                biber_ran_on: &s.biber_ran_on,
            },
            &mut runner,
            &mut on_pass,
        )
    };
    let outcome = match result {
        Ok(o) => o,
        // the pass of the new text says how that one compiles
        Err(e) if edited_since() => {
            log::info!("background pass of an older text: {e:#}");
            // text that needs longer than the patience must still get a layout while the user
            // types on
            *s.pass_patience.lock() *= 2;
            s.bg_signal.0.send(BgCmd::Pass).ok();
            return;
        }
        Err(e) => {
            failed(format!("background pass: {e:#}"));
            return;
        }
    };
    absorb(&outcome.capture);
    let outcome_cap = outcome.capture;
    // a run an edit ended early has references that are not settled: shown, not saved
    let ended_early = !outcome.aux_stable && outcome.passes < s.cfg.max_passes;
    let delivered = deliver_layout(
        s,
        t0,
        &outcome_cap,
        Origin::Pass {
            passes: outcome.passes,
            aux_stable: outcome.aux_stable,
            provisional: false,
            bib_error: outcome.bib_error,
        },
        spans,
        rev,
    );
    if delivered && !ended_early {
        save_restore(s, &outcome_cap, &texts, outcome.passes, false);
    }
}

/// Installs and delivers the layout the previous session saved, when `Session::open` found one
/// that applies. Saved units are matched to the files as they are now (host edits since open
/// included); the lines after a change, and every file after a change in another, are
/// recorded as changed since the layout so live results there carry `context_stale`.
fn restore_saved_layout(s: &Shared) {
    let Some(saved) = s.restore.lock().take() else {
        return;
    };
    let t0 = Instant::now();
    let cap = match crate::restore::load_capture(&saved) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("restoring the saved layout: {e:#}");
            return;
        }
    };
    let (spans, send_diagnostics) = {
        let files = s.files.lock();
        let policy = s.policy.lock().clone();
        let inputted = s.inputted.lock().clone();
        let r = crate::restore::spans::restored_spans(&saved.texts, &files, &policy, &inputted);
        let rev = s.source_revision.load(Ordering::SeqCst);
        let mut bg = s.bg_change.lock();
        for (file, line) in &r.changed {
            bg.entry(file.clone()).or_default().push((rev, *line));
        }
        for file in files.keys() {
            let other_changed = r.changed_files.iter().any(|f| f != file);
            if saved.inputs_changed || other_changed {
                bg.entry(file.clone()).or_default().push((rev, 0));
            }
        }
        (r.spans, r.changed_files.is_empty() && !saved.inputs_changed)
    };
    deliver_layout(s, t0, &cap, Origin::Restored { send_diagnostics }, spans, 0);
}

/// Saves the layout just delivered from `cap` for the next session on this build folder
/// (`crate::restore`). Runs before the next pass starts: that pass deletes the capture files the
/// save links. A failed save leaves the previous one in place.
fn save_restore(
    s: &Shared,
    cap: &crate::capture::CaptureResult,
    texts: &BTreeMap<String, String>,
    passes: u32,
    provisional: bool,
) {
    use crate::restore::{self, identity};
    if !s.cfg.restore_layout {
        return;
    }
    let started = Instant::now();
    // only the copy published for this layout: the pass's own PDF is rewritten in place by
    // the next pass in its slot, and a hard link to it would follow
    let layout_pdf = {
        let l = s.layout.lock();
        let published = s
            .cfg
            .build_dir
            .join("bg")
            .join(format!("layout-{}.pdf", l.layout_version));
        if l.pdf.as_ref() != Some(&published) {
            log::info!("not saving the layout: its PDF was not published");
            return;
        }
        published
    };
    let manifest = restore::Manifest {
        format: restore::RESTORE_FORMAT,
        rtex: env!("CARGO_PKG_VERSION").into(),
        support: identity::support_hash(&s.tl.rtex_texdir),
        tex: s
            .tex_identity
            .get_or_init(|| identity::TexIdentity::collect(&s.tl))
            .clone(),
        project_root: s.cfg.project_root.clone(),
        main: s.cfg.main_file.clone(),
        config: saved_config(&s.cfg),
        preamble: restore::preamble_key(texts, &s.cfg.main_file),
        files: BTreeMap::new(),
        inputs: project_inputs(&s.cfg, texts),
        layout: restore::SavedLayoutFacts {
            pages: cap.json.pages,
            passes,
            provisional,
            jobname: cap.jobname.clone(),
        },
    };
    let root = s.cfg.build_dir.join("bg").join("restore");
    if let Err(e) = restore::save(&root, cap, &layout_pdf, texts, manifest) {
        log::warn!("saving the layout for the next session: {e:#}");
    } else {
        log::debug!(
            "saved {} pages for restore in {:?}",
            cap.json.pages,
            started.elapsed()
        );
    }
}

/// The settings a saved layout depends on.
pub(super) fn saved_config(cfg: &super::SessionConfig) -> crate::restore::SavedConfig {
    crate::restore::SavedConfig {
        math_owner_attribute: cfg.math_owner_attribute,
        unit_envs: cfg.unit_envs.clone(),
        picture_cache: cfg.picture_cache,
    }
}

/// Use the same exclusions at save and open. Only the main file's own outputs
/// are excluded, so a figure PDF or another job's files still invalidate the layout.
pub(super) fn project_inputs(
    cfg: &super::SessionConfig,
    texts: &BTreeMap<String, String>,
) -> crate::restore::identity::InputStats {
    use crate::restore::identity::{InputStats, INPUT_WALK_CAP};
    let mut excluded: std::collections::BTreeSet<String> = texts.keys().cloned().collect();
    let main = Path::new(&cfg.main_file);
    for ext in [
        "pdf",
        "aux",
        "log",
        "fls",
        "fdb_latexmk",
        "synctex.gz",
        "synctex",
        "toc",
        "lof",
        "lot",
        "out",
        "blg",
        "bbl",
        "bcf",
        "run.xml",
        "nav",
        "snm",
        "vrb",
        "idx",
        "ilg",
        "ind",
    ] {
        excluded.insert(crate::paths::tex(&main.with_extension(ext)));
    }
    InputStats::walk(
        &cfg.project_root,
        std::slice::from_ref(&cfg.build_dir),
        &excluded,
        INPUT_WALK_CAP,
    )
}

/// One pass in a standby engine: the one prepared while the user typed if its preamble is
/// current, else a new one. Starts the next standby in the other slot before running.
fn standby_pass(
    s: &Shared,
    pre_hash: Option<u64>,
    texts: &BTreeMap<String, String>,
    unit_envs: &str,
    prepare_dir: &dyn Fn(&Path),
    finished: &dyn Fn(&crate::capture::CaptureResult),
    stop: StopCheck,
) -> Result<crate::capture::CaptureResult> {
    let ready = {
        let mut slot = s.standby.lock();
        match slot.take() {
            Some(mut w) => {
                if Some(w.preamble_hash) == pre_hash && w.is_alive() {
                    Some(w)
                } else {
                    w.kill();
                    None
                }
            }
            None => None,
        }
    };
    let w = match ready {
        Some(w) => w,
        None => {
            let slot = standby_slot(s);
            spawn_standby(s, texts, unit_envs, slot)?
        }
    };
    // this pass starts from the last one's aux family, then the next standby starts
    // in the other slot (whose previous results are consumed by now)
    prepare_dir(w.out_dir());
    let other = if w.src_dir.ends_with("src-body-0") {
        1
    } else {
        0
    };
    if let Ok(next) = spawn_standby(s, texts, unit_envs, other) {
        *s.standby.lock() = Some(next);
    }
    let cap = w.run(&s.cfg.project_root, texts, &s.cfg.main_file, Some(stop))?;
    finished(&cap);
    Ok(cap)
}

/// One pass in a fresh LuaLaTeX, in `dir`.
fn plain_pass(
    s: &Shared,
    dir: &Path,
    snap_dir: &Path,
    unit_envs: &str,
    prepare_dir: &dyn Fn(&Path),
    finished: &dyn Fn(&crate::capture::CaptureResult),
    stop: StopCheck,
) -> Result<crate::capture::CaptureResult> {
    prepare_dir(dir);
    let cap = crate::capture::run_capture_with(
        &s.tl,
        snap_dir,
        &s.cfg.main_file,
        dir,
        true,
        unit_envs,
        Some(stop),
    )?;
    finished(&cap);
    Ok(cap)
}

/// The document's picture environments, for the picture cache; none when it is off.
fn cacheable_pictures(
    s: &Shared,
    texts: &BTreeMap<String, String>,
) -> Vec<crate::piccache::PictureRef> {
    if s.cfg.picture_cache {
        let pre_hash = crate::piccache::preamble_hash(texts, &s.cfg.main_file);
        crate::piccache::scan_pictures(texts, &s.cfg.main_file, pre_hash)
    } else {
        Vec::new()
    }
}
