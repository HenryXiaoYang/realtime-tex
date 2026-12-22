# Background layout

After an edit, or on request, a session runs LuaLaTeX over the whole document and delivers a layout: the pages that changed as display lists, where every unit sits, and whether the document's references have settled. Each layout is saved in the build folder, and the next session on that folder shows it at once while its first pass runs.

## Sub-features

- `layout-first` delivers the first layout after a session opens.
- `layout-after-edit` delivers only the changed pages after an edit.
- `layout-convergence` reports `Converged`, `Converging`, `PassLimitReached`, or `Stale` when an edit landed while the pass ran and another pass follows.
- `layout-restore` delivers the last session's layout on reopening, before the first pass.
- `layout-diagnostics` reports LaTeX errors and warnings of the pass.

## How to get to it (user POV)

- Open a document in a host that drives `rtex serve`; the first layout arrives without a request.
- Make an edit that is routed to the background or that changes a unit's height; a pass starts after the debounce time (300 ms).
- Close and reopen a document with the same build folder; the last layout arrives first, marked `restored`.
- Send `{"cmd":"request_layout"}`.
- Send `{"cmd":"status"}` to read the current versions and convergence.

## Driving it with rtexctl

Preconditions:

- The baseline preconditions hold.

- **First layout.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN`. In the verdict, `first_layout.pages_total` is 10 and `first_layout.passes` is 2 for the generated book.
- **Changed pages only.** In the same verdict, `layout_after.pages_changed` is a subset of the pages, starting at the page of the edit, not all ten unless the edit moved every page break.
- **Convergence.** `layout_after.state` is `Converged`. Open `$E/transcript.jsonl` and read the `LayoutUpdate` events: each carries `passes`, `compile.state` and `convergence`.
- **Diagnostics.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN --text ' \undefinedmacro'`. The transcript has a `Diagnostics` event with `source` `background` whose items name `\undefinedmacro`, and the following `LayoutUpdate` has `compile.state` `CompiledWithErrors` and `convergence.state` `Converging` with the reason `1 compile errors`. The script exits 1 because the layout is not `Ok`; that is the expected result of this step.
- **Restored layout.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN`, then again with `--reopen`. The transcript of the second starts with a `LayoutUpdate` with `restored` true, `passes` 0, all ten pages in `pages_changed`, and `convergence` `Converging` with the reason `restored from the previous session`. The layouts after it have `restored` false and end `Converged`.
- **Restore turned off.** Straight after the previous step, run `(sleep 4; echo '{"cmd":"quit"}') | target/release/rtex serve --project $P --build build/verify-run/$RUN/session --no-restore-layout | grep -o '"restored":[a-z]*'`. It prints only `"restored":false`. Without the option the same command prints `"restored":true` first.
- **Proof.** The `LayoutUpdate` and `Diagnostics` lines of `$E/transcript.jsonl`.

## Gotchas

- A layout whose compile has errors reports `Converging` and no further pass follows until the source changes. Do not wait for `Converged` after it.
- A pass starts 300 ms after the last edit or `request_layout` (`SessionConfig::debounce`); a session's first pass starts at once. That wait is not pass time; `wall_ms` in the event is.
- `passes` is 2 for the generated book in an empty build folder. A folder that already holds the document's aux files settles in 1. After a restored layout, the first pass's `pages_changed` is empty when nothing changed.
- The check before a restore compares rtex's version and the content of `tex/`, not the binary. After a Rust change without a version bump, a reopened build folder still shows the layout the old binary saved. Drive without `--reopen`.
- A saved layout that is damaged, or was made under another preamble, TeX installation or setting, is skipped without an event. So nothing is restored after a `serve-edit.py` call that edited the preamble. `RUST_LOG=info` prints `not restoring the saved layout: <reason>` on stderr.
- A document whose bibliography program fails still converges, with biblatex's warning in `Diagnostics`. A `biber` that is not installed at all is different: the layout has `compile.state` `Failed`, `passes` 0 and `PassLimitReached`, with no pages, and `Diagnostics` says `running biber: No such file or directory`.
- Pass directories alternate between `session/bg/pass-0` and `pass-1`. Page lists are `main.rtex-page<n>.bin` there; `target/release/rtex dl2json FILE` prints one as JSON.
- The generated book has no citations, floats or table of contents. To verify those, generate `--variant mixed` or `--variant units` into the run's project folder before driving: `target/release/rtex gen-book --pages 10 --variant mixed --fonts lm-tfm --out $P`.
