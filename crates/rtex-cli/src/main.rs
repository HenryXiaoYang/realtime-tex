//! The `rtex` command: its subcommands and their options. Each subcommand's work is in its own
//! module (`serve`, `verify`, `bench`, `probe`, `slice`) or, for the small ones, in a function
//! below `main`.

use rtex_core::fixtures as gen_book;
mod bench;
mod probe;
mod serve;
mod slice;
mod verify;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "rtex",
    version,
    about = "Real-time LuaTeX compilation library driver"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Generate a deterministic fixture book.
    /// M1 vertical slice: capture, persistent server, display list, PDF check, timing.
    Slice {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "main.tex")]
        main: String,
        /// Index among eligible top-level paragraphs (default: the middle one).
        #[arg(long)]
        paragraph: Option<usize>,
        #[arg(long, default_value_t = 200)]
        edits: usize,
        #[arg(long, default_value = "build/slice")]
        build: PathBuf,
        #[arg(long)]
        json_out: Option<PathBuf>,
    },
    /// Run the fidelity layers over a whole project (all eligible paragraphs, all pages).
    Verify {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "main.tex")]
        main: String,
        #[arg(long, default_value = "build/verify")]
        build: PathBuf,
        #[arg(long, default_value_t = 150)]
        dpi: u32,
        /// Also run the rendered comparison (needs python3 + PyMuPDF).
        #[arg(long)]
        raster: bool,
        #[arg(long)]
        json_out: Option<PathBuf>,
        #[arg(long)]
        max_paragraphs: Option<usize>,
        /// Only these unit ids in layer 1 (comma separated).
        #[arg(long, value_delimiter = ',')]
        units: Vec<i64>,
        /// Print fast and capture rows of differing units.
        #[arg(long)]
        dump_rows: bool,
        /// Fail unless at least this many units are eligible for the fast path (regression gate).
        #[arg(long)]
        min_eligible: Option<usize>,
        /// Research: ignore the allow-list and let the row comparison judge every unit.
        #[arg(long)]
        permissive: bool,
        /// Pass layer 1 with up to this many differing units (fixtures with known state-dependent
        /// units, which the comparison must catch).
        #[arg(long)]
        max_differing: Option<usize>,
        /// Pass layer 1 only with exactly this many differing units (the known state-dependent
        /// units must be caught, neither more nor fewer).
        #[arg(long)]
        expect_differing: Option<usize>,
        /// Picture cache check: a second capture pass takes the pictures from the first pass's
        /// PDF; units, placements (and with --raster the rendered pages) must be identical.
        #[arg(long)]
        pic_cache: bool,
        /// With --pic-cache: fail unless at least this many pictures were recorded and reused.
        #[arg(long)]
        min_cached: Option<usize>,
        /// Observe host math ids carried by this LuaTeX attribute.
        #[arg(long)]
        math_owner_attribute: Option<u16>,
    },
    /// JSON-lines session front end (commands on stdin, events on stdout).
    Serve {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "main.tex")]
        main: String,
        #[arg(long)]
        build: Option<PathBuf>,
        /// Per-unit fast-path budget in milliseconds: a unit whose compiles take longer three
        /// times in a row goes to the background path until the next layout (default 50).
        #[arg(long, default_value_t = 50)]
        fast_budget_ms: u64,
        /// How units qualify for the fast path: probe (default) or allowlist.
        #[arg(long, default_value = "probe")]
        eligibility: String,
        /// Observe host math ids carried by this LuaTeX attribute.
        #[arg(long)]
        math_owner_attribute: Option<u16>,
        /// Kill a live compile that takes longer than this many milliseconds and restart the
        /// engine (default 5000).
        #[arg(long)]
        compile_timeout_ms: Option<u64>,
        /// Kill a background or export pass that takes longer than this many milliseconds; its
        /// layout reports `Failed` (default 300000, five minutes).
        #[arg(long)]
        pass_timeout_ms: Option<u64>,
        /// Draw every picture environment on every background pass instead of reusing the
        /// unchanged ones from an earlier pass's PDF.
        #[arg(long)]
        no_picture_cache: bool,
        /// Skip loading and saving layout snapshots. Existing snapshots are left in place.
        #[arg(long)]
        no_restore_layout: bool,
        /// Write diagnostics here: a bundle per engine failure (request source, context,
        /// server log and stage trace) and one line per live compile in requests.log
        /// (default: $RTEX_DEBUG_DIR when set).
        #[arg(long)]
        debug_dir: Option<PathBuf>,
    },
    /// Open a session, apply one edit, print the resulting paragraph update.
    Edit {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "main.tex")]
        main: String,
        #[arg(long)]
        byte: Option<usize>,
        /// Insert after the first occurrence of this text.
        #[arg(long)]
        find: Option<String>,
        #[arg(long, default_value = " edited")]
        text: String,
        #[arg(long, default_value_t = 60)]
        wait: u64,
    },
    /// Compare two PDFs for typesetting equality (content streams, fonts, images; metadata ignored).
    PdfCompare { a: PathBuf, b: PathBuf },
    /// Convert a binary display list to its JSON mirror.
    Dl2json { file: PathBuf },
    /// Check the installation: rtex's support files and LuaLaTeX. Exit status 1 when the
    /// support files are missing or `RTEX_TEXDIR` is wrong, 2 when LuaLaTeX is missing.
    Doctor,
    /// Benchmarks: in-engine line breaking (hardware factor) and warm round trips with gates.
    Bench {
        /// Projects to benchmark (fixture directories with main.tex).
        #[arg(long, num_args = 1..)]
        project: Vec<PathBuf>,
        #[arg(
            long,
            default_value = "short,medium,long,inline-math",
            value_delimiter = ','
        )]
        categories: Vec<String>,
        #[arg(long, default_value_t = 300)]
        samples: usize,
        #[arg(long, default_value_t = 100)]
        inner: usize,
        #[arg(long, default_value = "build/bench")]
        build: PathBuf,
        #[arg(long, default_value = "bench/results")]
        out: PathBuf,
        /// Fewer samples everywhere (smoke run).
        #[arg(long)]
        quick: bool,
    },
    /// Export a PDF through a session (clean build loop, status reported) and optionally compare
    /// it with an independent clean lualatex build. Exit status 1 when no PDF is written, the
    /// document has LaTeX errors or does not converge, or the comparison differs.
    Export {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "main.tex")]
        main: String,
        #[arg(long)]
        out: PathBuf,
        /// Also build the project independently and compare with `rtex pdf-compare` rules.
        #[arg(long)]
        check: bool,
    },
    /// Latency breakdown of the fast path (direct server, engine profile, session) on one project.
    Probe {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "main.tex")]
        main: String,
        #[arg(long, default_value_t = 200)]
        n: usize,
        #[arg(long, default_value = "build/probe")]
        build: PathBuf,
    },
    GenBook {
        #[arg(long, default_value_t = 10)]
        pages: u32,
        #[arg(long, value_enum, default_value_t = gen_book::Variant::Pure)]
        variant: gen_book::Variant,
        #[arg(long, value_enum, default_value_t = gen_book::FontSet::Pagella)]
        fonts: gen_book::FontSet,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long)]
        out: PathBuf,
    },
}

/// The command dispatch: one arm per command, each passing its options to the command's module.
fn main() -> anyhow::Result<()> {
    env_logger::init();
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Slice {
            project,
            main,
            paragraph,
            edits,
            build,
            json_out,
        } => {
            slice::run(slice::SliceOpts {
                project,
                main,
                paragraph,
                edits,
                build,
                json_out,
            })?;
        }
        Cmd::Verify {
            project,
            main,
            build,
            dpi,
            raster,
            json_out,
            max_paragraphs,
            units,
            dump_rows,
            min_eligible,
            permissive,
            max_differing,
            expect_differing,
            pic_cache,
            min_cached,
            math_owner_attribute,
        } => {
            let r = verify::run(verify::VerifyOpts {
                project,
                main,
                build,
                dpi,
                raster,
                json_out,
                max_paragraphs,
                units,
                dump_rows,
                min_eligible,
                permissive,
                max_differing,
                expect_differing,
                pic_cache,
                min_cached,
                math_owner_attribute,
            })?;
            if !r.passed() {
                std::process::exit(1);
            }
        }
        Cmd::Serve {
            project,
            main,
            build,
            fast_budget_ms,
            eligibility,
            math_owner_attribute,
            compile_timeout_ms,
            pass_timeout_ms,
            no_picture_cache,
            no_restore_layout,
            debug_dir,
        } => serve::run(
            project,
            main,
            build,
            fast_budget_ms,
            &eligibility,
            math_owner_attribute,
            serve::Timeouts {
                compile_ms: compile_timeout_ms,
                pass_ms: pass_timeout_ms,
            },
            !no_picture_cache,
            !no_restore_layout,
            debug_dir,
        )?,
        Cmd::Edit {
            project,
            main,
            byte,
            find,
            text,
            wait,
        } => serve::edit_once(project, main, byte, find, text, wait)?,
        Cmd::PdfCompare { a, b } => {
            let d = rtex_verify::pdfcompare::compare(&a, &b)?;
            println!("{}", serde_json::to_string_pretty(&d)?);
            if !d.equal {
                std::process::exit(1);
            }
        }
        Cmd::Doctor => {
            doctor();
        }
        Cmd::Dl2json { file } => {
            let bytes = std::fs::read(&file)?;
            let dl = rtex_dl::DisplayList::from_binary(&bytes)?;
            println!("{}", serde_json::to_string_pretty(&dl)?);
        }
        Cmd::Bench {
            project,
            categories,
            samples,
            inner,
            build,
            out,
            quick,
        } => {
            let (samples, inner) = if quick { (30, 10) } else { (samples, inner) };
            let r = bench::run_all(project, categories, samples, inner, build, out, quick)?;
            if !r.pass {
                std::process::exit(1);
            }
        }
        Cmd::Export {
            project,
            main,
            out,
            check,
        } => {
            export(project, main, out, check)?;
        }
        Cmd::Probe {
            project,
            main,
            n,
            build,
        } => probe::run(project, main, n, build)?,
        Cmd::GenBook {
            pages,
            variant,
            fonts,
            seed,
            out,
        } => {
            gen_book::generate(pages, variant, fonts, seed, &out)?;
            println!("wrote {}", out.display());
        }
    }
    Ok(())
}

/// `rtex doctor`: where the support files and LuaLaTeX are. Exits 1 without the support files,
/// 2 without LuaLaTeX.
fn doctor() {
    println!("rtex {}", env!("CARGO_PKG_VERSION"));
    let tex = rtex_core::texlive::find_rtex_texdir();
    match &tex {
        Ok(d) => println!("support files: {}", d.display()),
        Err(e) => println!("support files: missing ({e})"),
    }
    let lua = rtex_core::texlive::find_lualatex();
    match &lua {
        Ok((_, l)) => {
            let v = std::process::Command::new(l)
                .arg("--version")
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .map(str::to_string)
                })
                .unwrap_or_default();
            println!("lualatex: {} ({v})", l.display());
        }
        Err(e) => println!("lualatex: missing ({e})"),
    }
    if tex.is_err() {
        std::process::exit(1);
    }
    if lua.is_err() {
        std::process::exit(2);
    }
}

/// `rtex export`: a PDF through a session and, with `--check`, its comparison with an
/// independent clean build. Exits 1 when no PDF was written, the export did not converge (LaTeX
/// errors included) or the two differ.
fn export(project: PathBuf, main: String, out: PathBuf, check: bool) -> anyhow::Result<()> {
    let session = rtex_core::Session::open(rtex_core::SessionConfig::new(&project, main.clone()))?;
    let job = session.export_pdf(&out);
    let (ev, _) = session.wait_for(
        std::time::Duration::from_secs(1800),
        |e| matches!(e, rtex_core::Event::PdfExported { job_id, .. } if *job_id == job),
    );
    let Some(rtex_core::Event::PdfExported {
        path,
        status,
        converged,
        passes,
        ..
    }) = ev
    else {
        anyhow::bail!("no export result")
    };
    println!(
        "export: status {:?} converged {} passes {} path {:?}",
        status, converged, passes, path
    );
    session.close();
    // before the comparison, which would read an older file at `out`
    if path.is_none() {
        anyhow::bail!("no PDF written to {}", out.display());
    }
    let mut ok = converged;
    if check {
        let tl = rtex_core::texlive::TexLive::discover()?;
        let tmp = std::env::temp_dir().join(format!("rtex-export-check-{}", std::process::id()));
        let o = rtex_core::background::run_pass(
            &tl,
            &rtex_core::paths::canonical(&project)?,
            &main,
            &tmp,
            5,
            rtex_core::background::BibTool::Auto,
            false,
        )?;
        let d = rtex_verify::pdfcompare::compare(&out, &o.capture.pdf)?;
        println!(
            "independent clean build: {} passes, equal = {} {:?}",
            o.passes,
            d.equal,
            d.differences.iter().take(3).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&tmp);
        ok &= d.equal;
    }
    if !ok {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serve_args(extra: &[&str]) -> (Option<u64>, Option<u64>) {
        let mut argv = vec!["rtex", "serve", "--project", "p"];
        argv.extend_from_slice(extra);
        match Cli::try_parse_from(argv)
            .expect("serve arguments parse")
            .cmd
        {
            Cmd::Serve {
                compile_timeout_ms,
                pass_timeout_ms,
                ..
            } => (compile_timeout_ms, pass_timeout_ms),
            _ => panic!("expected the serve subcommand"),
        }
    }

    #[test]
    fn serve_timeouts_default_to_the_session_config() {
        assert_eq!(serve_args(&[]), (None, None));
    }

    #[test]
    fn serve_accepts_both_timeouts_in_milliseconds() {
        let parsed = serve_args(&["--compile-timeout-ms", "2000", "--pass-timeout-ms", "8000"]);
        assert_eq!(parsed, (Some(2000), Some(8000)));
    }
}
