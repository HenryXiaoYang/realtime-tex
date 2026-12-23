# Live edit

A host sends an edit to a session and receives, in about a millisecond, the re-typeset lines of the unit that was edited, as a display list with the pages and baselines where its rows go.

## Sub-features

- `live-par` re-typesets a plain paragraph.
- `live-routing` reports where an edit went (`fast`, `background`, `preamble`) and why.
- `live-follow-up` delivers a layout after the edit with the changed pages, and the live rows are the same in it.
- `live-half-typed` answers a command typed without its argument with an error, and the live engine goes on.
- `live-restored` edits live on the layout restored from the last session, before any pass has finished.
- `live-cli` does one edit from the command line.

## How to get to it (user POV)

- Type in an editor whose host drives `rtex serve` (the `edit` command).
- Run `rtex edit --project DIR --find TEXT --text TEXT` in a terminal.
- Call `apply_edit` on a `Session` (Rust) or `rtex_session_apply_edit` (C); covered by `cargo test`.

## Driving it with rtexctl

Preconditions:

- The baseline preconditions hold.
- The text you edit is in the body, inside a paragraph.

- **Edit a paragraph.** Insert text at the start of a paragraph in the middle of the book. Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN`. The verdict has `"routed": "fast"`, `"paragraph": {"status": "ok", …}` with `glyphs` above 0 and `equals_layout` true, and exit code 0. `equals_layout` compares every glyph of the live rows (character, place in the row, size) with the same unit in the layout after the edit.
- **Edit a chosen place.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN --find 'Baseline export' --text ' (edited)'`. The same fields hold.
- **Follow-up layout.** In the same verdict, `layout_after.compile` is `Ok`, `layout_after.state` is `Converged`, and `pages_changed` lists at least the page of the edit.
- **Half-typed command.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN --find 'Baseline export' --text ' $x + \frac$ and'`. The verdict has `"routed": "fast"`, `"paragraph": {"status": "error", …}` and `layout_after.compile` `CompiledWithErrors`; the script exits 1, as expected. The transcript has no `EngineState` with `Restarting`.
- **A blank line beside a blank line.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN --text $'\n'`. The verdict has `"routed": "background"`, `"reasons": ["unchanged"]`, no `paragraph`, and an empty `pages_changed` in the layout that the script asked for; it exits 1, as expected.
- **Routing of a preamble edit.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN --find '\usepackage{amsmath}' --text '%'`. The verdict has `"routed": "preamble"` and no `paragraph`; the script exits 1 because no live update exists for that edit. That exit is the expected result of this step.
- **Edit on a restored layout.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN`, then with `--reopen --find 'Baseline export'`. In the second verdict `first_layout` has `"restored": true` and `"passes": 0`, `routed` is `fast`, `paragraph.status` is `ok`, `paragraph.context_stale` is false, and `layout_after.state` is `Converged`; exit code 0. In the transcript the edit is usually sent before `EngineState` `Ready` (the two are not ordered), and the `ParagraphUpdate` follows once the engine is ready. Edit another paragraph than the first call did: the first call's edit is in the saved layout and not in the file, so that paragraph has no placement and borrows its neighbour's context (`context_stale: true`).
- **CLI entry.** Run `target/release/rtex edit --project $P --find 'Baseline export' --text ' (edited)' > $E/edit-cli.txt 2>&1; cat $E/edit-cli.txt`. The output has a `layout v1 (…)` line (`Converged`, or `Converging` when a pass took 2 s or more), `routed fast`, and a `paragraph … ok in … ms` line with a `fragment page …` line under it.
- **Proof.** `$E/live-edit.json` and the `sent` line with the events after it in `$E/transcript.jsonl`.

## Gotchas

- `serve-edit.py` overwrites `live-edit.json` and `transcript.jsonl` on each call. Copy them aside before a second drive if you need both.
- Each `serve-edit.py` call starts a new session on the unchanged project, in an empty session folder unless `--reopen` is given. The edit is in the session's buffer, never in the project's files; the session's own folder keeps a copy of it.
- A plain edit that keeps the paragraph's row count gets no layout until one is requested. A pass follows on its own when the row count or the height changed (`pagination_stale: true` in the `ParagraphUpdate`), when units were added or removed, when a counter or a macro definition in the unit changed, when a blank line right after an environment came or went, when the result is `ok_degraded`, or when the edit went to the background with a reason other than `unchanged`. None follows a `status: error`. That is why `serve-edit.py` always sends `request_layout`. A script that waits for a layout without asking can wait forever.
- `rtex edit` exits 0 also when the edit went to the background or the paragraph's status is `error`. When the engine hands the edit back, it waits 60 s (`--wait`) first. Read its output, not its exit code.
- `routed: fast` is where the edit was sent. The engine can still hand it to the background; then a `BackgroundScheduled` event comes instead of the `ParagraphUpdate`, and `serve-edit.py` prints `FAIL:` with the reasons and exits 1. In a copy of `fixtures/corpus/counters` as the run's project, `--find 'Equations can'` shows it.
- An edit sent before any layout, restored or not, is routed `background`: the engine has no context for the unit yet. The compile that is running then ends after its current pass with a `Stale` layout, which does not have the edit even though its `source_revision` names it. The next one has it.
- `status: ok` does not prove the glyphs are right; `equals_layout` does, for the one unit you edited. It is also false when the unit has no place on a changed page. It does not compare colours, rules or images. `fidelity.md` checks every unit, but with its unedited text.
- The default `--find` is a blank line, so the text lands at the start of a paragraph and begins with a space. That is harmless for a paragraph and wrong for a test of a specific construct: pass `--find`.
