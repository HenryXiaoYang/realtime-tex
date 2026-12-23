# PDF export

A session builds the document without the capture package, up to five passes, and writes a PDF. When `converged` is true, it equals what plain LuaLaTeX produces.

## Sub-features

- `export-cli` exports from the command line.
- `export-check` compares the export with an independent clean build.
- `export-session` exports the session's edited buffer, not the file on disk.

## How to get to it (user POV)

- Run `rtex export --project DIR --out FILE [--check]`.
- Send `{"cmd":"export_pdf","out":"FILE"}` to `rtex serve` and wait for `PdfExported`.

## Driving it with rtexctl

Preconditions:

- The baseline preconditions hold.

- **Export and check.** Run `target/release/rtex export --project $P --out $E/export.pdf --check > $E/export.txt 2>&1; echo "exit $?" >> $E/export.txt; cat $E/export.txt`. The output has `export: status Ok converged true passes 2` (`passes 1` when `$P/build/rtex` holds an earlier export) and `independent clean build: 2 passes, equal = true []`, and the exit code is 0.
- **The file exists.** Run `ls -l $E/export.pdf`. It is a PDF of roughly 200 KB for the 10-page book.
- **Compare two PDFs yourself.** Run `target/release/rtex pdf-compare A.pdf B.pdf`. It compares page count, page size, content streams, fonts and images and ignores metadata. It prints a JSON object with `equal` and `differences` and exits 1 when they differ.
- **Export the edited buffer.** Export through a session that holds an edit, then make the same edit in a copy of the project and compare:

  ```sh
  .claude/skills/verify-rtex/scripts/serve-edit.py $RUN --text ' QZXJ' --export $E/session.pdf
  D=build/verify-run/$RUN/edited; mkdir -p $D
  python3 -c 'import json,sys; v=json.load(open(sys.argv[1])); s=open(sys.argv[2],"rb").read(); n=v["edit_at_byte"]; open(sys.argv[3],"wb").write(s[:n]+v["inserted"].encode()+s[n:])' $E/live-edit.json $P/main.tex $D/main.tex
  target/release/rtex export --project $D --out $E/edited.pdf --check
  target/release/rtex pdf-compare $E/session.pdf $E/edited.pdf   # equal true, exit 0
  target/release/rtex pdf-compare $E/session.pdf $E/export.pdf   # equal false, exit 1, page 6 names QZXJ
  ```

  The verdict's `export` has `status` `{"state": "Ok"}`, `converged` true and `disk_unchanged` true.
- **Proof.** `$E/export.txt`, `$E/export.pdf`, `$E/live-edit.json` and the two comparisons.

## Gotchas

- `rtex export` has no `--build` option: it builds in `$P/build/rtex`, inside the run's project. Do not export a project a session is running on.
- `equal = true` with an empty list is the pass. A non-empty list names what differs, at most three entries of it; `pdf-compare` prints more.
- `rtex export` exits 1 when `path` is `None` or `converged` is false (LaTeX errors included), with or without `--check`. With `--check` it also exits 1 when the PDFs differ. When `path` is `None`, a file already at `--out` is an old one.
- A build that makes no PDF after an earlier good export still copies the earlier PDF to `--out` and gives its path, with `converged` false. Delete `$P/build/rtex/export` before you test a document that fails.
- `quit` ends the process without waiting for a running export. Wait for `PdfExported` first, as `serve-edit.py` does.
