//! Locating the TeX Live binaries and preparing the environment our engine processes run in.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

#[derive(Debug, Clone)]
pub struct TexLive {
    pub bin_dir: Option<PathBuf>,
    pub lualatex: PathBuf,
    /// Repository `tex/` directory holding rtex's Lua and LaTeX files.
    pub rtex_texdir: PathBuf,
    /// The real project directory, handed to LuaLaTeX as `$RTEX_PROJECT_DIR` (see
    /// [`INPUT_PATH_HOOK`]).
    pub project_dir: Option<PathBuf>,
    /// The main file's folder relative to the project (`cv/sop` for `cv/sop/sop.tex`), handed to
    /// LuaLaTeX as `$RTEX_MAIN_DIR`; `None` for a main file at the top of the project.
    pub main_dir: Option<String>,
    /// Optional source ownership attribute, passed to the live and capture processes.
    pub math_owner_attribute: Option<u16>,
}

/// TeX run first on every LuaLaTeX command line rtex builds: puts the main file's folder and
/// the real project directory on LaTeX's `\input@path`. LaTeX runs at the top of the project,
/// so a main file in a subfolder (`cv/sop/sop.tex`) reads `\input{body}` from that subfolder
/// as `latexmk -cd` would (`lualatex_cmd` also puts the folder on `TEXINPUTS` ahead of `.`, so
/// a same-named file at the top does not win); passes run in a copy of the project, so a path
/// that leaves it (`\input{../shared/x}`, `\graphicspath{{../figures/}}`) would miss. `\input`,
/// `\IfFileExists` retry a name not found under each `\input@path` entry; the import package
/// (`\subimport`, `\subfile`) tries the entries first, so the copy (`./`) goes before the real
/// folders, or TeX would read the saved file instead of the editor's text and report it by its
/// absolute path, which matches no source span (plugin #40). graphicx searches
/// its `\graphicspath` list instead, so at `\begin{document}` the main file's folder and a copy
/// of each relative entry under it go first, and copies under the real folders last. (No `%`,
/// `#` or `~` here: this is read as TeX.)
pub const INPUT_PATH_HOOK: &str = concat!(
    r#"\directlua{local d=os.getenv("RTEX_PROJECT_DIR") local m=os.getenv("RTEX_MAIN_DIR") local p="" if m then p="{"..m.."/}" end if d then p=p.."{./}" if m then p=p.."{"..d.."/"..m.."/}" end p=p.."{"..d.."/}" end if p=="" then else token.set_macro("input@path",p) end}"#,
    r#"\AddToHook{begindocument/before}{\directlua{local d=os.getenv("RTEX_PROJECT_DIR") local m=os.getenv("RTEX_MAIN_DIR") local g=token.get_macro("Ginput@path") if g and (d or m) then local pre,post="","" if m then pre="{"..m.."/}" end for e in g:gmatch("{(.-)}") do if not (e:match("^/") or e:match("^[A-Za-z]:")) then if m then pre=pre.."{"..m.."/"..e.."}" if d then post=post.."{"..d.."/"..m.."/"..e.."}" end end if d then post=post.."{"..d.."/"..e.."}" end end end token.set_macro("Ginput@path",pre..g..post) end}}"#
);

/// Find the directory containing rtex's `tex/` support files: `$RTEX_TEXDIR`, then next to the
/// running executable as the release archives lay it out (`<prefix>/bin/rtex` with
/// `<prefix>/share/rtex/tex`, or a `tex/` beside or above the executable), then the source tree
/// this crate was built from.
pub fn find_rtex_texdir() -> Result<PathBuf> {
    let is_texdir = |d: &Path| d.join("rtex-dl.lua").is_file();
    if let Some(p) = std::env::var_os("RTEX_TEXDIR").map(PathBuf::from) {
        if !is_texdir(&p) {
            bail!("no rtex-dl.lua in RTEX_TEXDIR={}", p.display());
        }
        // absolute: LuaLaTeX runs in another directory
        return Ok(crate::paths::canonical(&p)?);
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| crate::paths::canonical(&e).ok())
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        for c in [
            dir.join("../share/rtex/tex"),
            dir.join("tex"),
            dir.join("../tex"),
        ] {
            if is_texdir(&c) {
                return Ok(crate::paths::canonical(&c)?);
            }
        }
    }
    // Compile-time location of this crate → <repo>/tex
    let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tex");
    if is_texdir(&candidate) {
        return Ok(crate::paths::canonical(&candidate)?);
    }
    bail!("cannot locate rtex's tex/ support files; set RTEX_TEXDIR")
}

/// Find `lualatex`: in `$RTEX_TEXLIVE_BIN` when set, else on `PATH`. Returns the directory from
/// `$RTEX_TEXLIVE_BIN` (if any) and the executable.
pub fn find_lualatex() -> Result<(Option<PathBuf>, PathBuf)> {
    let bin_dir = std::env::var_os("RTEX_TEXLIVE_BIN").map(PathBuf::from);
    let lualatex = match &bin_dir {
        Some(d) => d.join(crate::paths::exe("lualatex")),
        None => which("lualatex").context(
            "lualatex not found on PATH: install TeX Live or MiKTeX, or set RTEX_TEXLIVE_BIN to the directory that contains lualatex",
        )?,
    };
    if !lualatex.exists() {
        bail!("lualatex not found at {}", lualatex.display());
    }
    Ok((bin_dir, lualatex))
}

/// `cmd.spawn()`, one at a time. On macOS a pipe is made in two steps, the second of which keeps
/// other children from inheriting it. A process started in between holds it open, and whoever
/// reads a finished pass's stdout to its end then waits for that process too.
pub(crate) fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    static STARTING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _one = STARTING.lock();
    cmd.spawn()
}

/// `cmd.output()` started with [`spawn`].
pub(crate) fn output(cmd: &mut Command) -> std::io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(cmd)?.wait_with_output()
}

impl TexLive {
    pub fn discover() -> Result<TexLive> {
        let (bin_dir, lualatex) = find_lualatex()?;
        Ok(TexLive {
            bin_dir,
            lualatex,
            rtex_texdir: find_rtex_texdir()?,
            project_dir: None,
            main_dir: None,
            math_owner_attribute: None,
        })
    }

    /// A `Command` for lualatex with the environment rtex needs: our tex/ dirs on the search
    /// paths, unrestricted file writing (we control the inputs), untruncated log lines.
    pub fn lualatex_cmd(&self, cwd: &Path) -> Command {
        let mut c = Command::new(&self.lualatex);
        c.current_dir(cwd);
        use crate::paths::{prepend_search, tex};
        let mut first = format!("{}//", tex(&self.rtex_texdir.join("latex")));
        if let Some(m) = &self.main_dir {
            // before kpathsea's `.`: a name found in the main file's folder wins over a
            // same-named file at the top, as with `latexmk -cd` (relative to `cwd`)
            first = format!("{first}{}{m}", crate::paths::SEARCH_SEP);
        }
        let texinputs = prepend_search(&first, "TEXINPUTS");
        let luainputs = prepend_search(&format!("{}//", tex(&self.rtex_texdir)), "LUAINPUTS");
        c.env("TEXINPUTS", texinputs)
            .env("LUAINPUTS", luainputs)
            .env("openout_any", "a")
            // MiKTeX's equivalent of openout_any=a: without it LuaTeX may not write outside
            // the output directory, which includes the live engine's response pipe on Windows
            .env("MIKTEX_ALLOWUNSAFEOUTPUTFILES", "1")
            .env("max_print_line", "100000")
            .env("error_line", "254")
            .env("half_error_line", "238");
        // Do not let an ambient environment variable opt a session into observation.
        c.env_remove("RTEX_MATH_OWNER_ATTRIBUTE");
        if let Some(n) = self.math_owner_attribute {
            c.env("RTEX_MATH_OWNER_ATTRIBUTE", n.to_string());
        }
        if let Some(d) = &self.bin_dir {
            crate::paths::prepend_bin_dir(&mut c, d);
        }
        if let Some(p) = &self.project_dir {
            c.env("RTEX_PROJECT_DIR", tex(p));
        }
        if let Some(m) = &self.main_dir {
            c.env("RTEX_MAIN_DIR", m);
        }
        c
    }
}

fn which(name: &str) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").context("PATH unset")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(crate::paths::exe(name));
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("{name} not found")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Starts processes from several threads for `time`. Returns how many had a pipe as stdout,
    /// and how many of those pipes were still open half a second after their process had ended
    /// (a few milliseconds are normal on macOS).
    fn held_open(
        start: fn(&mut Command) -> std::io::Result<Child>,
        time: Duration,
    ) -> (usize, usize) {
        use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
        use std::os::fd::AsFd;
        let t0 = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(move || {
                    let mut others = Vec::new();
                    while t0.elapsed() < time {
                        others.push(start(Command::new("sleep").arg("1")).unwrap());
                        if others.len() == 50 {
                            others.drain(..).for_each(|mut c| {
                                c.wait().unwrap();
                            });
                        }
                    }
                    others.iter_mut().for_each(|c| {
                        c.wait().unwrap();
                    });
                });
            }
            let (mut all, mut held) = (0, 0);
            while t0.elapsed() < time {
                let mut c = start(Command::new("true").stdout(Stdio::piped())).unwrap();
                c.wait().unwrap();
                let out = c.stdout.take().unwrap();
                let mut fds = [PollFd::new(out.as_fd(), PollFlags::POLLIN)];
                poll(&mut fds, PollTimeout::from(500u16)).unwrap();
                let closed = fds[0]
                    .revents()
                    .is_some_and(|r| r.contains(PollFlags::POLLHUP));
                all += 1;
                held += usize::from(!closed);
            }
            (all, held)
        })
    }

    /// A pass's stdout ends with the pass, whatever starts beside it. Without the lock in
    /// `spawn` this fails on macOS, now and then.
    #[test]
    fn a_process_started_at_the_same_moment_does_not_hold_a_pipe() {
        let (all, held) = held_open(spawn, Duration::from_secs(2));
        assert!(all > 0);
        assert_eq!(held, 0, "of {all}");
    }
}
