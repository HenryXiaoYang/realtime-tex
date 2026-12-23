# Background layout

After an edit, or on request, a session runs LuaLaTeX over the whole document and delivers a layout: the pages that changed as display lists, where every unit sits, and whether the document's references have settled. Each layout is saved in the build folder, except one that an edit overtook, and the next session on that folder shows it at once while its first pass runs.

## Sub-features

- `layout-first` delivers the first layout after a session opens.
- `layout-after-edit` delivers only the changed pages after an edit.
- `layout-convergence` reports `Converged`, `Converging`, `PassLimitReached`, or `Stale` when an edit landed while the pass ran. The compile then ends after that pass, and another one follows.
- `layout-restore` delivers the last session's layout on reopening, before the first pass.
- `layout-biber` runs biber again only when what it reads changed.
- `layout-diagnostics` reports LaTeX errors and warnings of the pass.

## How to get to it (user POV)

- Open a document in a host that drives `rtex serve`; the first layout arrives without a request.
- Make an edit that is routed to the background (with a reason other than `unchanged`) or that changes a unit's height; a pass starts after the debounce time (300 ms).
- Close and reopen a document with the same build folder; the last layout arrives first, marked `restored`.
- Send `{"cmd":"request_layout"}`.
- Send `{"cmd":"status"}` to read the current versions and convergence.

## Driving it with rtexctl

Preconditions:

- The baseline preconditions hold.

- **First layout.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN`. In the verdict, `first_layout.pages_total` is 10 and `first_layout.passes` is 2 for the generated book.
- **Changed pages only.** In the same verdict, `layout_after.pages_changed` is a subset of the pages, starting at the page of the edit, not all ten unless the edit moved every page break.
- **Convergence.** `layout_after.state` is `Converged`. Open `$E/transcript.jsonl` and read the `LayoutUpdate` events: each carries `passes`, `compile.state` and `convergence`.
- **Diagnostics.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN --text ' \undefinedmacro'`. The transcript has a `Diagnostics` event with `source` `background` whose items name `\undefinedmacro`, and the following `LayoutUpdate` has `compile.state` `CompiledWithErrors` and `convergence.state` `Converging` with the reason `1 compile errors`. The script exits 1 because the paragraph has an error; that is the expected result of this step.
- **Restored layout.** Run `.claude/skills/verify-rtex/scripts/serve-edit.py $RUN`, then again with `--reopen`. The first `LayoutUpdate` in the transcript of the second has `restored` true, `passes` 0, all ten pages in `pages_changed`, and `convergence` `Converging` with the reason `restored from the previous session`. The layouts after it have `restored` false and end `Converged`.
- **Restore turned off.** Straight after the previous step, run `(sleep 4; echo '{"cmd":"quit"}') | target/release/rtex serve --project $P --build build/verify-run/$RUN/session --no-restore-layout | grep -o '"restored":[a-z]*'`. It prints only `"restored":false`. Without the option the same command prints `"restored":true` first.
- **Overtaken pass and biber.** Use a run of its own, because this replaces its project. It needs `biber` and takes about a minute; raise the pauses on a slow machine.

  ```sh
  S=build/verify-run/$RUN/session; rm -rf $S $E/blg.txt
  target/release/rtex gen-book --pages 10 --variant mixed --fonts lm-tfm --out $P
  AT=$(grep -bo '\\printbibliography' $P/main.tex | cut -d: -f1)
  blg() { cksum < "$(ls -t $S/bg/pass-?/main.blg | head -1)" >> $E/blg.txt; }   # biber's log changes when it runs
  ( sleep 0.5; printf '{"cmd":"edit","path":"main.tex","start":%s,"end":%s,"text":"Added, see~\\\\cite{knuth1981}.\\n\\n"}\n' $AT $AT
    sleep 28; blg; echo '{"cmd":"request_layout"}'; sleep 8; blg
    sed -i.bak 's/Knuth/Lamport/' $P/refs.bib; echo '{"cmd":"request_layout"}'; sleep 15; blg
    echo '{"cmd":"quit"}' ) | target/release/rtex serve --project $P --build $S > $E/background.jsonl
  grep -oE '"convergence":[{][^}]*[}]|"passes":[0-9]*' $E/background.jsonl; cat $E/blg.txt
  ```

  The first layout is `Stale` with `passes` 1, and the next is `Converged`. If the first is not `Stale`, the edit missed the first pass: change the 0.5 s. Lines 1 and 2 of `blg.txt` are equal, because a request alone does not run biber. Line 3 differs, because `refs.bib` changed. The session does not watch files, so the request is needed.
- **Proof.** The `LayoutUpdate` and `Diagnostics` lines of `$E/transcript.jsonl`.

## Gotchas

- A layout whose compile has errors reports `Converging` with the reason `N compile errors`, and no further pass follows until the source changes. Do not wait for `Converged` after it. With the reason `another pass is running` (sent when a pass took 2 s or more), or with `Stale`, another pass does follow.
- A pass starts 300 ms after `request_layout` or the last edit that needs one (`SessionConfig::debounce`), or after the pass that is running; a session's first pass starts at once. That wait is not pass time; `wall_ms` in the event is.
- `passes` is 2 for the generated book in an empty build folder. A folder that already holds the document's aux files settles in 1. After a restored layout, the first pass's `pages_changed` is empty when nothing changed. After a `serve-edit.py` call it lists the edited page, because that edit is in the saved layout and not in the file.
- The check before a restore compares rtex's version and the content of `tex/`, not the binary. After a Rust change without a version bump, a reopened build folder still shows the layout the old binary saved. Drive without `--reopen`.
- A saved layout that is damaged, or was made under another preamble, TeX installation or setting, is skipped without an event. So nothing is restored after a `serve-edit.py` call that edited the preamble. `RUST_LOG=info` prints `not restoring the saved layout: <reason>` on stderr.
- A document whose bibliography program fails still converges, with biblatex's warning in `Diagnostics`. The same holds when `biber` or `bibtex` is not installed, and `Diagnostics` then also has the warning `biber could not be run, …`. Only in that second case does an export report `converged: false`; it still writes the PDF.
- Pass directories alternate between `session/bg/pass-0` and `pass-1`. Page lists are `main.rtex-page<n>.bin` there; `target/release/rtex dl2json FILE` prints one as JSON.
- The generated book has no citations, floats or table of contents. To verify those, generate `--variant mixed` or `--variant units` into the run's project folder before driving: `target/release/rtex gen-book --pages 10 --variant mixed --fonts lm-tfm --out $P`.
