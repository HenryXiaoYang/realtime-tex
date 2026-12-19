//! Restoring the last layout on reopen: by default each layout with pages is saved under
//! `<build>/bg/restore/`, and a session that opens on the same build folder installs it before
//! its first pass when nothing it depends on changed
//! (see `docs/how-it-works.md`).

pub mod identity;
pub mod spans;

use crate::capture::CaptureResult;
use anyhow::{Context, Result};
use identity::{InputStats, TexIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The layout of a save's files and manifest; a save of another format is never restored.
pub const RESTORE_FORMAT: u32 = 1;

/// What a saved layout was made from: a later session restores it only when all of it still
/// holds (`check`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// The rtex version that saved it.
    pub rtex: String,
    /// `identity::support_hash` of rtex's TeX files.
    pub support: String,
    pub tex: TexIdentity,
    pub project_root: PathBuf,
    pub main: String,
    pub config: SavedConfig,
    /// `preamble_key` of the texts the layout was made from.
    pub preamble: String,
    /// SHA-256 of each saved text (`src/<path>`), by project-relative path.
    pub files: BTreeMap<String, String>,
    /// The project's other files when the layout was saved.
    pub inputs: InputStats,
    pub layout: SavedLayoutFacts,
}

/// The settings that change what a pass produces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedConfig {
    pub math_owner_attribute: Option<u16>,
    pub unit_envs: Vec<String>,
    pub picture_cache: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLayoutFacts {
    pub pages: i64,
    pub passes: u32,
    /// A provisional layout (another pass was running when it was delivered).
    pub provisional: bool,
    pub jobname: String,
}

/// SHA-256 of `text`, as hex.
pub fn sha256_hex(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// SHA-256 of the main file's preamble with its `\input`s inlined: a saved layout whose
/// preamble differs from today's is never restored.
pub fn preamble_key(texts: &BTreeMap<String, String>, main: &str) -> String {
    let pre = texts
        .get(main)
        .and_then(|t| crate::split_preamble(t))
        .map(|(p, _)| crate::document::expand_inputs(p, texts))
        .unwrap_or_default();
    sha256_hex(&pre)
}

#[derive(Serialize, Deserialize)]
struct Pointer {
    dir: String,
}

/// The save `current.json` names, if it names one that exists.
pub fn current_dir(restore_root: &Path) -> Option<PathBuf> {
    let p: Pointer =
        serde_json::from_slice(&std::fs::read(restore_root.join("current.json")).ok()?).ok()?;
    serial_of(&p.dir)?;
    let dir = restore_root.join(&p.dir);
    (!dir.is_symlink() && dir.is_dir()).then_some(dir)
}

/// Writes temp then renames, so a reader sees the old file or the new one.
fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename {}", tmp.display()))
}

/// A hard link to `from` at `to` (a copy where links fail: another volume, no support).
fn link_or_copy(from: &Path, to: &Path) -> Result<()> {
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).with_context(|| format!("copy {}", from.display()))?;
    }
    Ok(())
}

fn serial_of(name: &str) -> Option<u64> {
    name.strip_prefix("l-")?.parse().ok()
}

/// Saves a delivered layout under `restore_root`: a new `l-<n>/` with the pass's capture
/// (linked, not copied), `layout_pdf` as `<job>.pdf`, the log, the aux family, the texts the
/// pass compiled (`src/`) and `manifest`; then `current.json` names it and older saves go.
/// Populates the file hashes from the texts actually written. External texts make the
/// input record incomplete and are never copied.
/// Until the pointer moves, the previous save stays the one a session restores.
pub fn save(
    restore_root: &Path,
    cap: &CaptureResult,
    layout_pdf: &Path,
    texts: &BTreeMap<String, String>,
    mut manifest: Manifest,
) -> Result<PathBuf> {
    std::fs::create_dir_all(restore_root)
        .with_context(|| format!("create {}", restore_root.display()))?;
    let serial = std::fs::read_dir(restore_root)?
        .flatten()
        .filter_map(|e| serial_of(&e.file_name().to_string_lossy()))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .context("layout serial exhausted")?;
    let name = format!("l-{serial}");
    let dir = restore_root.join(&name);
    std::fs::create_dir(&dir).with_context(|| format!("create {}", dir.display()))?;
    let mut write = || -> Result<()> {
        let job = &cap.jobname;
        link_or_copy(
            &cap.out_dir.join(format!("{job}.rtex.json")),
            &dir.join(format!("{job}.rtex.json")),
        )?;
        for n in 1..=cap.json.pages {
            let f = format!("{job}.rtex-page{n}.bin");
            link_or_copy(&cap.out_dir.join(&f), &dir.join(&f))?;
        }
        link_or_copy(layout_pdf, &dir.join(format!("{job}.pdf")))?;
        std::fs::copy(&cap.log, dir.join(format!("{job}.log")))
            .with_context(|| format!("copy {}", cap.log.display()))?;
        crate::background::copy_aux_family(&cap.out_dir, &dir)?;
        manifest.files.clear();
        for (path, text) in texts {
            // Never join an external \input to the snapshot root. Keep the
            // remaining pages usable, but don't trust diagnostics or live context.
            let Ok(to) = src_path(&dir, path) else {
                manifest.inputs.complete = false;
                continue;
            };
            manifest.files.insert(path.clone(), sha256_hex(text));
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&to, text).with_context(|| format!("write {}", to.display()))?;
        }
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        write_atomic(
            &restore_root.join("current.json"),
            &serde_json::to_vec(&Pointer { dir: name.clone() })?,
        )?;
        Ok(())
    };
    if let Err(err) = write() {
        // A failed export may have linked many pages. Only discard our new
        // directory. The pointer still names the previous complete save.
        let _ = std::fs::remove_dir_all(&dir);
        return Err(err);
    }
    for e in std::fs::read_dir(restore_root)?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n != name && serial_of(&n).is_some() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    Ok(dir)
}

/// A save that passed `check`: what the session installs before its first pass.
#[derive(Debug, Clone)]
pub struct Saved {
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// The texts the saved layout was made from (`src/`).
    pub texts: BTreeMap<String, String>,
    /// The project's other files differ from the save's record (or it was incomplete): every
    /// live result is flagged until the first pass.
    pub inputs_changed: bool,
}

/// What a save must match to be restored.
pub struct Expected<'a> {
    pub support: String,
    pub project_root: &'a Path,
    pub main: &'a str,
    pub config: SavedConfig,
    pub preamble: String,
    pub inputs: InputStats,
}

/// The save in `restore_root` if it applies: `Ok(None)` when there is none, `Err(reason)` when
/// there is one that does not (a normal start). Reads files and their stats; starts no process.
pub fn check(restore_root: &Path, expect: &Expected) -> std::result::Result<Option<Saved>, String> {
    if !restore_root.join("current.json").exists() {
        return Ok(None);
    }
    let dir = current_dir(restore_root).ok_or("current.json names no saved layout")?;
    let m: Manifest = std::fs::read(dir.join("manifest.json"))
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        .map_err(|e| format!("manifest: {e}"))?;
    if m.format != RESTORE_FORMAT {
        return Err(format!(
            "format {} (this rtex reads {RESTORE_FORMAT})",
            m.format
        ));
    }
    if m.rtex != env!("CARGO_PKG_VERSION") || m.support != expect.support {
        return Err(format!("saved by rtex {} with other support files", m.rtex));
    }
    if !m.tex.still_holds() {
        return Err("the TeX installation changed".into());
    }
    if m.project_root != expect.project_root || m.main != expect.main {
        return Err("saved for another project or main file".into());
    }
    if m.config != expect.config {
        return Err("saved with other settings".into());
    }
    if m.preamble != expect.preamble {
        return Err("the preamble changed".into());
    }
    let mut texts = BTreeMap::new();
    for (path, hash) in &m.files {
        let text = src_path(&dir, path)
            .and_then(|p| Ok(std::fs::read_to_string(p)?))
            .map_err(|e| format!("saved text {path}: {e}"))?;
        if sha256_hex(&text) != *hash {
            return Err(format!("saved text {path} is damaged"));
        }
        texts.insert(path.clone(), text);
    }
    let inputs_changed = m.inputs != expect.inputs || !m.inputs.complete;
    Ok(Some(Saved {
        dir,
        manifest: m,
        texts,
        inputs_changed,
    }))
}

/// Where the saved text of `key` lives in the save `dir`. Refuses a key that is not a plain
/// relative path: `join` with an absolute one (a drive-letter `\input` on Windows) would leave
/// the save directory and write over the user's own file.
pub(crate) fn src_path(dir: &Path, key: &str) -> Result<PathBuf> {
    let p = Path::new(key);
    let plain = p
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if key.is_empty() || !plain {
        anyhow::bail!("{key:?} is not a path inside the project");
    }
    Ok(dir.join("src").join(p))
}

/// The saved pass's capture, read as `collect_capture` reads a pass's.
pub fn load_capture(saved: &Saved) -> Result<CaptureResult> {
    let job = &saved.manifest.layout.jobname;
    let jp = saved.dir.join(format!("{job}.rtex.json"));
    let mut json: crate::capture::CaptureJson = serde_json::from_str(
        &std::fs::read_to_string(&jp).with_context(|| format!("read {}", jp.display()))?,
    )
    .with_context(|| format!("parse {}", jp.display()))?;
    json.finalize();
    Ok(CaptureResult {
        out_dir: saved.dir.clone(),
        jobname: job.clone(),
        json,
        pdf: saved.dir.join(format!("{job}.pdf")),
        log: saved.dir.join(format!("{job}.log")),
        wall: std::time::Duration::ZERO,
        exit_ok: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rtex-restore-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A capture directory as a pass leaves it, and the layout PDF its delivery published.
    fn fake_pass(root: &Path) -> (CaptureResult, PathBuf) {
        let out = root.join("pass-0");
        std::fs::create_dir_all(out.join("sub")).unwrap();
        for (name, text) in [
            ("main.rtex.json", "{\"pages\": 2}"),
            ("main.rtex-page1.bin", "page one"),
            ("main.rtex-page2.bin", "page two"),
            ("main.log", "log"),
            ("main.aux", "\\relax"),
            ("main.bbl", "bbl"),
            ("sub/ch.aux", "\\relax"),
            ("main.pdf", "pass pdf"),
        ] {
            std::fs::write(out.join(name), text).unwrap();
        }
        let json = crate::capture::CaptureJson {
            pages: 2,
            ..Default::default()
        };
        let cap = CaptureResult {
            out_dir: out.clone(),
            jobname: "main".into(),
            json,
            pdf: out.join("main.pdf"),
            log: out.join("main.log"),
            wall: std::time::Duration::ZERO,
            exit_ok: true,
        };
        let pdf = root.join("layout-1.pdf");
        std::fs::write(&pdf, "layout pdf").unwrap();
        (cap, pdf)
    }

    fn manifest() -> Manifest {
        Manifest {
            format: RESTORE_FORMAT,
            rtex: env!("CARGO_PKG_VERSION").into(),
            support: "s".into(),
            tex: TexIdentity {
                lualatex: None,
                fmt: None,
                ls_r: vec![],
            },
            project_root: "/p".into(),
            main: "main.tex".into(),
            config: SavedConfig {
                math_owner_attribute: None,
                unit_envs: vec![],
                picture_cache: true,
            },
            preamble: "pre".into(),
            files: BTreeMap::from([("main.tex".into(), sha256_hex("text"))]),
            inputs: InputStats {
                complete: true,
                files: BTreeMap::new(),
            },
            layout: SavedLayoutFacts {
                pages: 2,
                passes: 1,
                provisional: false,
                jobname: "main".into(),
            },
        }
    }

    fn texts() -> BTreeMap<String, String> {
        BTreeMap::from([("main.tex".into(), "text".into())])
    }

    #[test]
    fn a_failed_save_releases_partial_files_and_preserves_the_pointer() {
        let root = tmp("partial");
        let (cap, pdf) = fake_pass(&root);
        let restore = root.join("restore");
        let saved = save(&restore, &cap, &pdf, &texts(), manifest()).unwrap();
        assert!(save(
            &restore,
            &cap,
            &root.join("missing.pdf"),
            &texts(),
            manifest()
        )
        .is_err());
        assert_eq!(current_dir(&restore), Some(saved));
        assert!(!restore.join("l-2").exists());
        std::fs::write(restore.join("current.json"), br#"{"dir":".."}"#).unwrap();
        assert!(current_dir(&restore).is_none());
    }

    #[test]
    fn save_writes_a_complete_directory_and_the_pointer() {
        let root = tmp("save");
        let (cap, pdf) = fake_pass(&root);
        let restore = root.join("restore");
        let dir = save(&restore, &cap, &pdf, &texts(), manifest()).unwrap();
        assert_eq!(dir, restore.join("l-1"));
        assert_eq!(current_dir(&restore), Some(restore.join("l-1")));
        for f in [
            "main.rtex.json",
            "main.rtex-page1.bin",
            "main.rtex-page2.bin",
            "main.log",
            "main.aux",
            "main.bbl",
            "sub/ch.aux",
            "src/main.tex",
            "manifest.json",
        ] {
            assert!(dir.join(f).is_file(), "{f} missing");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("main.pdf")).unwrap(),
            "layout pdf"
        );
        let back: Manifest =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(back, manifest());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();
            assert_eq!(
                ino(&dir.join("main.rtex-page1.bin")),
                ino(&cap.out_dir.join("main.rtex-page1.bin"))
            );
        }
    }

    #[test]
    fn a_second_save_replaces_the_first() {
        let root = tmp("second");
        let (cap, pdf) = fake_pass(&root);
        let restore = root.join("restore");
        save(&restore, &cap, &pdf, &texts(), manifest()).unwrap();
        save(&restore, &cap, &pdf, &texts(), manifest()).unwrap();
        assert_eq!(current_dir(&restore), Some(restore.join("l-2")));
        assert!(!restore.join("l-1").exists());
    }

    #[test]
    fn an_interrupted_save_keeps_the_previous_one() {
        let root = tmp("interrupted");
        let (cap, pdf) = fake_pass(&root);
        let restore = root.join("restore");
        save(&restore, &cap, &pdf, &texts(), manifest()).unwrap();
        std::fs::create_dir_all(restore.join("l-7")).unwrap();
        std::fs::write(restore.join("l-7/main.rtex.json"), "{").unwrap();
        assert_eq!(current_dir(&restore), Some(restore.join("l-1")));
        let next = save(&restore, &cap, &pdf, &texts(), manifest()).unwrap();
        assert_eq!(next, restore.join("l-8"));
        assert!(!restore.join("l-7").exists());
    }

    #[test]
    fn a_save_into_an_unusable_folder_fails_cleanly() {
        let root = tmp("unusable");
        let (cap, pdf) = fake_pass(&root);
        let restore = root.join("restore");
        std::fs::write(&restore, "not a folder").unwrap();
        assert!(save(&restore, &cap, &pdf, &texts(), manifest()).is_err());
    }

    #[test]
    fn external_text_is_omitted_and_the_remaining_snapshot_is_incomplete() {
        let root = tmp("outside");
        let (cap, pdf) = fake_pass(&root);
        let restore = root.join("restore");
        let outside = root.join("user-file.tex");
        std::fs::write(&outside, "the user's own text").unwrap();
        let mut t = texts();
        // on Windows a drive-letter \input (C:/shared/macros) gives an absolute key like this
        t.insert(outside.to_string_lossy().into_owned(), "snapshot".into());
        let mut record = manifest();
        record.tex.lualatex = identity::FileStat::of(&pdf);
        let dir = save(&restore, &cap, &pdf, &t, record).unwrap();
        let m: Manifest =
            serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        assert!(!m.inputs.complete);
        assert_eq!(m.files, manifest().files);
        let expected = Expected {
            support: m.support,
            project_root: &m.project_root,
            main: &m.main,
            config: m.config,
            preamble: m.preamble,
            inputs: m.inputs,
        };
        let loaded = check(&restore, &expected).unwrap().unwrap();
        assert!(loaded.inputs_changed);
        assert_eq!(loaded.texts, texts());
        assert_eq!(
            std::fs::read_to_string(dir.join("src/main.tex")).unwrap(),
            "text"
        );
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "the user's own text"
        );
        assert!(src_path(Path::new("/x"), "../up.tex").is_err());
        assert!(src_path(Path::new("/x"), "chapters/one.tex").is_ok());
    }

    #[test]
    fn the_preamble_key_follows_its_inputs() {
        let mut t = BTreeMap::from([
            (
                "main.tex".to_string(),
                "\\documentclass{article}\n\\input{defs}\n\\begin{document}\nx\n\\end{document}\n"
                    .to_string(),
            ),
            ("defs.tex".to_string(), "\\newcommand\\a{1}\n".to_string()),
        ]);
        let k0 = preamble_key(&t, "main.tex");
        t.insert("defs.tex".into(), "\\newcommand\\a{2}\n".into());
        assert_ne!(preamble_key(&t, "main.tex"), k0);
    }
}
