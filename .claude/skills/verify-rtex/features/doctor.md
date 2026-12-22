# Doctor

`rtex doctor` tells a user whether rtex can run: where its TeX support files are and which LuaLaTeX it will use.

## Sub-features

- `doctor-ok` prints the version, the support-file directory and the LuaLaTeX banner.
- `doctor-missing-support` exits 1 when the support files are not found or `RTEX_TEXDIR` is wrong.
- `doctor-missing-lualatex` exits 2 when LuaLaTeX is not found.

## How to get to it (user POV)

- Run `rtex doctor`, or `bin/rtex doctor` in an unpacked release archive.

## Driving it with rtexctl

Preconditions:

- `target/release/rtex` exists (`rtexctl.sh launch $RUN`).
- `RTEX_TEXDIR` is unset.

- **Healthy.** Run `target/release/rtex doctor > $E/doctor.txt 2>&1; echo "exit $?" >> $E/doctor.txt; cat $E/doctor.txt`. Three lines: `rtex <version>`, `support files: <this checkout>/tex`, `lualatex: <path> (This is LuaHBTeX, …)`. Exit code 0.
- **No LuaLaTeX.** Run `env -u RTEX_TEXLIVE_BIN PATH=/usr/bin:/bin target/release/rtex doctor; echo "exit $?"`. Exit code 2 and `lualatex: missing (lualatex not found on PATH …)`.
- **No support files.** On Linux as root (else `unshare -rm`), run `unshare -m sh -c 'mount -t tmpfs none tex && target/release/rtex doctor; echo "exit $?"'`. It hides `tex/` for that one process only. Exit code 1 and `support files: missing (…)`.
- **Wrong `RTEX_TEXDIR`.** Run `RTEX_TEXDIR=/nonexistent target/release/rtex doctor; echo "exit $?"`. Exit code 1 and `support files: missing (no rtex-dl.lua in RTEX_TEXDIR=/nonexistent)`.
- **Proof.** `$E/doctor.txt`.

## Gotchas

- A binary built from this checkout finds `tex/` through its build path wherever the binary is, as long as the checkout exists. Moving the binary does not reproduce `doctor-missing-support`; hiding `tex/` does.
- When `RTEX_TEXLIVE_BIN` is set, even to an empty value, only that folder is searched and `PATH` is ignored.
- The no-LuaLaTeX step assumes no `lualatex` in `/usr/bin` or `/bin`.
