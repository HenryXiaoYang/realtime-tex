//! Delivering a finished pass (`passes`) as a layout: installing it, matching units to spans, warming the live engine, and the `LayoutUpdate` event.

use super::diag::*;
use super::events::*;
use super::state::*;
use crate::document::{FileBuf, ParaId, Revision};
use crate::eligibility::{
    check_engine_unit, classify_source, classify_source_with, runs_into_title, Policy, UnitShape,
};
use crate::layout::{LayoutStore, SnapshotSpan};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(super) fn layout_failed(s: &Shared, t0: Instant, rev: Revision, msg: String) {
    s.events
        .send(Event::Diagnostics {
            source: "background".into(),
            items: vec![Diagnostic {
                severity: "error".into(),
                file: None,
                line: None,
                message: msg.clone(),
                context: None,
            }],
        })
        .ok();
    *s.convergence.lock() = Some(Convergence::PassLimitReached {
        passes: 0,
        reasons: vec![msg.clone()],
    });
    s.events
        .send(Event::LayoutUpdate {
            versions: Versions {
                source_revision: rev,
                ..Default::default()
            },
            compile: CompileStatus::Failed,
            convergence: Convergence::PassLimitReached {
                passes: 0,
                reasons: vec![msg],
            },
            passes: 0,
            pages_changed: vec![],
            pages_total: 0,
            placements: vec![],
            eligible_paragraphs: vec![],
            pdf_fallback: None,
            restored: false,
            wall_ms: t0.elapsed().as_millis() as u64,
        })
        .ok();
}

/// Withdraw the `fast:<unit>` diagnostics of live-engine failures that a layout of revision
/// `rev` supersedes (it typeset the failing source or a later one): an empty set per source.
pub(super) fn withdraw_fast_failures(s: &Shared, rev: Revision) {
    let mut withdrawn = Vec::new();
    s.fast_failures.lock().retain(|par_id, at| {
        let superseded = *at <= rev;
        if superseded {
            withdrawn.push(*par_id);
        }
        !superseded
    });
    for par_id in withdrawn {
        s.events
            .send(Event::Diagnostics {
                source: format!("fast:{par_id:?}"),
                items: vec![],
            })
            .ok();
    }
}

/// The reason a restored layout's convergence gives.
pub(super) const RESTORED_REASON: &str = "restored from the previous session";

/// Where a delivered layout comes from.
pub(super) enum Origin {
    /// A background pass (`provisional`: another pass of the run is still running).
    Pass {
        passes: u32,
        aux_stable: bool,
        provisional: bool,
        /// `PassOutcome::bib_error`, shown as a warning.
        bib_error: Option<String>,
    },
    /// The layout the previous session saved, before this session's first pass. Its
    /// diagnostics are sent only when no file changed since (their lines would be off).
    Restored { send_diagnostics: bool },
}

/// Installs a layout as the current one and tells the host. A pass's `provisional` layout is
/// one of a run that is not stable yet (another pass follows): usable, its convergence is
/// `Converging`. False when nothing was installed (a failed compile or install); a restored
/// layout that cannot be installed sends nothing, so the session starts as it would without
/// a save.
pub(super) fn deliver_layout(
    s: &Shared,
    t0: Instant,
    cap: &crate::capture::CaptureResult,
    origin: Origin,
    spans: Vec<SnapshotSpan>,
    rev: Revision,
) -> bool {
    let (passes, aux_stable, provisional, bib_error, restored, send_diagnostics) = match origin {
        Origin::Pass {
            passes,
            aux_stable,
            provisional,
            bib_error,
        } => (passes, aux_stable, provisional, bib_error, false, true),
        Origin::Restored { send_diagnostics } => (0, true, false, None, true, send_diagnostics),
    };
    withdraw_fast_failures(s, rev);
    let (mut diagnostics, errors, compile) = pass_diagnostics(s, cap);
    diagnostics.extend(bib_error.map(|message| Diagnostic {
        severity: "warning".into(),
        file: None,
        line: None,
        message,
        context: None,
    }));
    if compile == CompileStatus::Failed {
        if restored {
            log::info!("not restoring the saved layout: its log reports no pages");
            return false;
        }
        send_no_pages(s, t0, rev, passes, diagnostics, compile);
        return false;
    }
    // Reading the pass and classifying its units takes tens of ms on a long document: done on a
    // store of its own and a copy of the files, so a keystroke waits for neither. Only this
    // thread writes the layout, so `next` still follows it at the swap.
    let mut next = s.layout.lock().successor();
    let changed = match install(&mut next, cap, spans, rev, restored) {
        Ok(changed) => changed,
        Err(e) if restored => {
            log::info!("not restoring the saved layout: {e:#}");
            return false;
        }
        Err(e) => {
            layout_failed(s, t0, rev, format!("install layout: {e}"));
            return false;
        }
    };
    if restored {
        // open linked the saved PDF here; copying it onto its own link would truncate it
        next.pdf = Some(s.cfg.build_dir.join("bg").join("layout-1.pdf"));
    } else {
        s.first_pass_done.store(true, Ordering::SeqCst);
        publish_layout_pdf(s, cap, &mut next);
    }
    let pages_changed: Vec<PageUpdate> = changed
        .iter()
        .filter_map(|n| {
            next.pages.get(n).map(|dl| PageUpdate {
                page: *n,
                exact: dl.is_exact(),
                hash: next.page_hashes[n],
                dl: (**dl).clone(),
            })
        })
        .collect();
    // the fallback is named whenever the layout has a degraded page, changed in this
    // layout or not: a host that keeps one PDF per layout needs the current file
    let any_degraded = next.pages.values().any(|dl| !dl.is_exact());
    let pdf_fallback = next.pdf.clone().filter(|_| any_degraded);
    // also when empty: the set replaces the previous pass's, so fixed errors go away
    if send_diagnostics {
        s.events
            .send(Event::Diagnostics {
                source: "background".into(),
                items: diagnostics,
            })
            .ok();
    }
    // a preamble edit changes the policy after the text: the generation says when it is done
    let source_state = || {
        (
            s.source_revision.load(Ordering::SeqCst),
            s.engine_generation.load(Ordering::SeqCst),
        )
    };
    let classified = (0..3).find_map(|_| {
        let (at, files, policy) = {
            let files = s.files.lock();
            (source_state(), files.clone(), s.policy.lock().clone())
        };
        let units = placements_and_eligibility(&next, &files, &policy);
        #[cfg(test)]
        super::install_race::before_swap(s);
        (source_state() == at).then_some((at, units))
    });

    // lock order everywhere: files, then layout, then policy or live. Held from here until the
    // event is sent: an edit is either in this layout's `convergence` (the host keeps its live
    // result) or its result comes after the event.
    let files = s.files.lock();
    let (placements, eligible, eligible_strict) = match classified {
        Some((at, units)) if at == source_state() => units,
        // typed on all the while
        _ => {
            let policy = s.policy.lock().clone();
            placements_and_eligibility(&next, &files, &policy)
        }
    };
    let versions = Versions {
        source_revision: s.source_revision.load(Ordering::SeqCst),
        context_revision: next.context_revision,
        engine_generation: s.engine_generation.load(Ordering::SeqCst),
        layout_version: next.layout_version,
    };
    let mut layout = s.layout.lock();
    let old = std::mem::replace(&mut *layout, next);
    {
        let mut live = s.live.lock();
        match compile {
            // the state the live engine starts units from no longer comes from text that crashed it
            CompileStatus::Ok if !restored => live.on_clean_pass(rev),
            CompileStatus::CompiledWithErrors { .. } => live.on_unclean_pass(),
            _ => {}
        }
        // borrowed contexts, live rows and placements are superseded by the new placements, and
        // facts tagged with an older layout no longer apply
        live.on_new_layout(versions.layout_version);
    }
    let convergence = if restored {
        Convergence::Converging {
            pass: 0,
            reasons: vec![RESTORED_REASON.into()],
        }
    } else {
        convergence_of(s, rev, passes, aux_stable, provisional, errors)
    };
    *s.convergence.lock() = Some(convergence.clone());
    s.events
        .send(Event::LayoutUpdate {
            versions,
            compile,
            convergence: convergence.clone(),
            passes,
            pages_changed,
            pages_total: cap.json.pages,
            placements,
            eligible_paragraphs: eligible,
            pdf_fallback,
            restored,
            wall_ms: t0.elapsed().as_millis() as u64,
        })
        .ok();
    drop(layout);
    drop(files);
    drop(old);
    warm_engine(
        s,
        if restored {
            s.source_revision.load(Ordering::SeqCst)
        } else {
            rev
        },
        &eligible_strict,
    );
    if matches!(convergence, Convergence::Stale { .. }) {
        s.bg_signal.0.send(BgCmd::Pass).ok();
    }
    true
}

/// The pass's diagnostics, how many are errors, and what that makes of the compile.
fn pass_diagnostics(
    s: &Shared,
    cap: &crate::capture::CaptureResult,
) -> (Vec<Diagnostic>, usize, CompileStatus) {
    let mut diagnostics = parse_log(&cap.log);
    for d in &mut diagnostics {
        // the standby reads the preamble from rtex-preamble.tex (same line numbers)
        if d.file
            .as_deref()
            .map(|f| f.ends_with("rtex-preamble.tex"))
            .unwrap_or(false)
        {
            d.file = Some(s.cfg.main_file.clone());
        }
    }
    let errors = diagnostics.iter().filter(|d| d.severity == "error").count();
    let compile = if cap.json.pages == 0 {
        CompileStatus::Failed
    } else if errors > 0 {
        CompileStatus::CompiledWithErrors { count: errors }
    } else {
        CompileStatus::Ok
    };
    (diagnostics, errors, compile)
}

/// A pass that produced no pages: its diagnostics and a layout that says so.
fn send_no_pages(
    s: &Shared,
    t0: Instant,
    rev: Revision,
    passes: u32,
    diagnostics: Vec<Diagnostic>,
    compile: CompileStatus,
) {
    s.events
        .send(Event::Diagnostics {
            source: "background".into(),
            items: diagnostics,
        })
        .ok();
    s.events
        .send(Event::LayoutUpdate {
            versions: Versions {
                source_revision: rev,
                ..Default::default()
            },
            compile,
            convergence: Convergence::PassLimitReached {
                passes,
                reasons: vec!["no pages".into()],
            },
            passes,
            pages_changed: vec![],
            pages_total: 0,
            placements: vec![],
            eligible_paragraphs: vec![],
            pdf_fallback: None,
            restored: false,
            wall_ms: t0.elapsed().as_millis() as u64,
        })
        .ok();
}

/// `LayoutStore::install`; for a restored layout, also drops the mappings of the saved spans
/// whose text changed (`restore::spans`), which were installed under placeholder ids.
fn install(
    layout: &mut LayoutStore,
    cap: &crate::capture::CaptureResult,
    spans: Vec<SnapshotSpan>,
    rev: Revision,
    restored: bool,
) -> anyhow::Result<Vec<i64>> {
    let placeholders: std::collections::HashSet<ParaId> = if restored {
        spans
            .iter()
            .map(|sp| sp.id)
            .filter(|id| id.0 >= crate::restore::spans::PLACEHOLDER_BASE)
            .collect()
    } else {
        Default::default()
    };
    let changed = layout.install(cap, spans, rev)?;
    layout.unmap_spans(&placeholders);
    Ok(changed)
}

/// Copies the pass's PDF to `layout-<version>.pdf`, the file hosts draw degraded pages from.
fn publish_layout_pdf(s: &Shared, cap: &crate::capture::CaptureResult, layout: &mut LayoutStore) {
    // the PDF hosts render degraded pages from: a copy per layout, since the next
    // pass (started right after this one, a provisional layout's in particular)
    // rewrites the pass PDF while the host reads it
    let v = layout.layout_version;
    let bg = s.cfg.build_dir.join("bg");
    let stable = bg.join(format!("layout-{v}.pdf"));
    // a new file, never a copy onto the old one: the name may be a hard link to a saved
    // layout's PDF (a restore that failed after open linked it), which a copy would rewrite
    let _ = std::fs::remove_file(&stable);
    match std::fs::copy(&cap.pdf, &stable) {
        Ok(_) => {
            layout.pdf = Some(stable.clone());
            // the two previous copies stay: a host may still be reading the layout
            // before the one it is replacing
            if v >= 3 {
                let _ = std::fs::remove_file(bg.join(format!("layout-{}.pdf", v - 3)));
            }
            // build/bg/<jobname>.pdf and .log: the latest layout, for hosts that
            // name these files themselves (a link to the copy; nothing writes
            // them in place)
            let main_pdf = bg.join(format!("{}.pdf", cap.jobname));
            let _ = std::fs::remove_file(&main_pdf);
            if std::fs::hard_link(&stable, &main_pdf).is_err() {
                let _ = std::fs::copy(&stable, &main_pdf);
            }
            let _ = std::fs::copy(&cap.log, bg.join(format!("{}.log", cap.jobname)));
        }
        Err(e) => log::warn!("layout PDF copy: {e}"),
    }
}

/// Where every mapped unit sits, which units may take the live path, and which of those the
/// allow-list knows in full (safe to compile unprobed).
fn placements_and_eligibility(
    layout: &LayoutStore,
    files: &BTreeMap<String, FileBuf>,
    policy: &Policy,
) -> (Vec<ParagraphPlacement>, Vec<ParaId>, Vec<ParaId>) {
    let mut placements = Vec::new();
    let mut eligible = Vec::new();
    // units whose vocabulary the allow-list fully knows (safe to compile unprobed)
    let mut eligible_strict: Vec<ParaId> = Vec::new();
    for (id, idx) in &layout.by_span {
        let eu = &layout.units[*idx];
        let c = &eu.captured;
        let rows: Vec<(i64, i64)> = c.placements.iter().map(|p| (p.x, p.y)).collect();
        let kind = match c.kind.as_str() {
            "par" => "par".to_string(),
            k => format!("{k}:{}", c.name.clone().unwrap_or_default()),
        };
        if let Some((frags, _)) = layout.fragments(*id, &rows) {
            placements.push(ParagraphPlacement {
                par_id: *id,
                fragments: frags,
                lines: eu.rows(),
                kind,
            });
        }
        let has_ctx = eu.has_context();
        let span_text = files.values().find_map(|fb| fb.span_text(*id));
        // eligible = capture facts clean AND the span's source passes the allow-list with the
        // shape the capture saw (what apply_edit will decide for a one-character edit)
        let source_ok = layout
            .snapshot_spans
            .iter()
            .find(|sp| sp.id == *id)
            .map(|sp| !sp.background_only)
            .unwrap_or(false)
            && span_text
                .map(|text| {
                    let (shape, _) = classify_source(text, policy);
                    match (&shape, c.kind.as_str()) {
                        (UnitShape::Par, "par") => true,
                        (UnitShape::Env(n), "env") => Some(n.as_str()) == c.name.as_deref(),
                        (UnitShape::Heading(n), "heading") => Some(n.as_str()) == c.name.as_deref(),
                        _ => false,
                    }
                })
                .unwrap_or(false);
        if source_ok
            && !layout.splits_paragraph(*id)
            && check_engine_unit(
                &c.kind,
                &c.everypar,
                has_ctx,
                eu.rows(),
                &eu.flags,
                c.name
                    .as_deref()
                    .filter(|_| c.runin && !span_text.is_some_and(runs_into_title)),
            )
            .is_empty()
        {
            eligible.push(*id);
            let strict_ok = span_text
                .map(|text| classify_source_with(text, policy, false).1.is_empty())
                .unwrap_or(false);
            if strict_ok {
                eligible_strict.push(*id);
            }
        }
    }
    placements.sort_by_key(|p| p.par_id);
    eligible.sort();
    eligible_strict.sort();
    (placements, eligible, eligible_strict)
}

/// Queues one warm-up compile for the live engine after a layout.
fn warm_engine(s: &Shared, rev: Revision, eligible_strict: &[ParaId]) {
    // warm the engine: compile the first allow-listed paragraph once so fonts are loaded before
    // the first real keystroke (never an unprobed unit: it could leak state). Skip a unit whose
    // compile already leaked (\maketitle in title-page mode redefines \maketitle): warming it
    // again restarts the engine and schedules a pass, whose layout would warm it again, forever.
    // The same goes for any warm-up that hung or crashed the engine (`warmup_failed`).
    let warm_id = {
        let live = s.live.lock();
        if live.warmup_failed {
            return;
        }
        eligible_strict
            .iter()
            .copied()
            .find(|id| live.get(*id).is_none_or(|u| u.leak.is_none()))
    };
    if let Some(id) = warm_id {
        let files = s.files.lock();
        let layout = s.layout.lock();
        if let (Some(eu), Some(text)) = (
            layout.unit(id),
            files.values().find_map(|fb| fb.span_text(id)),
        ) {
            let mut p = s.pending.lock();
            if let std::collections::btree_map::Entry::Vacant(e) = p.entry(id) {
                // exercise the font variants and math a body paragraph commonly needs so their
                // font instances are loaded before the first real keystroke
                let warm = format!("{} \\emph{{warm}} \\textbf{{warm}} \\textit{{warm}} \\textsc{{warm}} {{\\small warm}} $x^2_i + \\alpha \\sum \\frac{{1}}{{2}} \\mathbf{{v}}$", text.trim_end_matches('\n'));
                e.insert(FastRequest {
                    warmup: true,
                    par_id: id,
                    edit_id: 0,
                    span_hash: 0,
                    source: warm,
                    pics: String::new(),
                    pics_n: 0,
                    seq: eu.uid,
                    ctx: None,
                    versions: Versions {
                        source_revision: rev,
                        context_revision: layout.context_revision,
                        engine_generation: s.engine_generation.load(Ordering::SeqCst),
                        layout_version: layout.layout_version,
                    },
                    context_stale: false,
                    expected_rows: 0,
                    probe: false,
                    pics_required: false,
                });
                s.pending_signal.0.send(()).ok();
            }
        }
    }
}

/// Whether the document has settled with this pass, and if not, why.
fn convergence_of(
    s: &Shared,
    rev: Revision,
    passes: u32,
    aux_stable: bool,
    provisional: bool,
    errors: usize,
) -> Convergence {
    let current = s.source_revision.load(Ordering::SeqCst);
    let mut reasons = Vec::new();
    if !aux_stable {
        reasons.push("aux family still changing".into());
    }
    if errors > 0 {
        reasons.push(format!("{errors} compile errors"));
    }

    if current > rev {
        Convergence::Stale {
            pending_since: rev + 1,
        }
    } else if provisional {
        Convergence::Converging {
            pass: passes,
            reasons: vec!["another pass is running".into()],
        }
    } else if aux_stable && errors == 0 {
        Convergence::Converged
    } else if !aux_stable && passes >= s.cfg.max_passes {
        Convergence::PassLimitReached {
            passes,
            reasons: reasons.clone(),
        }
    } else {
        Convergence::Converging {
            pass: passes,
            reasons: reasons.clone(),
        }
    }
}
