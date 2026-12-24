//! What a saved layout depends on outside the project's `.tex` texts: rtex's own TeX files, the
//! TeX installation, and the project's other files.

use crate::texlive::TexLive;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

/// How many of the project's other files a save records before it gives up and marks the record
/// incomplete (a restored layout then flags every live result as possibly stale).
pub const INPUT_WALK_CAP: usize = 10_000;

/// A file's size and modification time: what a later session compares to tell it changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStat {
    pub path: PathBuf,
    pub size: u64,
    /// Nanoseconds since the Unix epoch (negative before it).
    pub mtime_ns: i64,
}

impl FileStat {
    /// `None` when `path` cannot be read (missing, no permission).
    pub fn of(path: &Path) -> Option<FileStat> {
        let (size, mtime_ns) = size_and_mtime(&std::fs::metadata(path).ok()?);
        Some(FileStat {
            path: path.to_path_buf(),
            size,
            mtime_ns,
        })
    }
}

fn size_and_mtime(m: &std::fs::Metadata) -> (u64, i64) {
    let mtime = m
        .modified()
        .ok()
        .map_or(0, |t| match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i64,
            Err(e) => -(e.duration().as_nanos() as i64),
        });
    (m.len(), mtime)
}

/// SHA-256 (hex) of every regular file under `dir`, in sorted relative-path order: each file adds
/// its `/`-separated relative path, a zero byte, and its bytes.
pub fn hash_tree(dir: &Path) -> String {
    fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            match e.file_type() {
                Ok(t) if t.is_dir() => collect(&e.path(), &r, out),
                Ok(_) if e.path().is_file() => out.push((r, e.path())),
                _ => {}
            }
        }
    }
    let mut files = Vec::new();
    collect(dir, "", &mut files);
    files.sort();
    let mut h = Sha256::new();
    for (rel, path) in files {
        h.update(rel.as_bytes());
        h.update([0u8]);
        h.update(std::fs::read(path).unwrap_or_default());
    }
    hex::encode(h.finalize())
}

/// [`hash_tree`] of rtex's own TeX files, computed once per process for each folder: a saved
/// layout made with other `rtex-capture` or engine files is never restored.
pub fn support_hash(texdir: &Path) -> String {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(h) = cache.lock().unwrap().get(texdir) {
        return h.clone();
    }
    let h = hash_tree(texdir);
    cache
        .lock()
        .unwrap()
        .insert(texdir.to_path_buf(), h.clone());
    h
}

/// The TeX installation a layout was made with: the engine binary, its format file and the
/// package databases (`ls-R`). Resolved with `kpsewhich` when a layout is saved; a later session
/// only re-reads the sizes and times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TexIdentity {
    pub lualatex: Option<FileStat>,
    pub fmt: Option<FileStat>,
    pub ls_r: Vec<FileStat>,
}

impl TexIdentity {
    /// Runs `kpsewhich` (from `tl.bin_dir` when set); a part it cannot resolve stays empty.
    pub fn collect(tl: &TexLive) -> TexIdentity {
        let kpsewhich = |args: &[&str]| -> Option<String> {
            let exe = match &tl.bin_dir {
                Some(d) => d.join("kpsewhich"),
                None => PathBuf::from("kpsewhich"),
            };
            let out = crate::texlive::output(Command::new(exe).args(args)).ok()?;
            let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
            (out.status.success() && !s.is_empty()).then_some(s)
        };
        let fmt = kpsewhich(&["-engine=luahbtex", "lualatex.fmt"])
            .or_else(|| kpsewhich(&["-engine=luatex", "lualatex.fmt"]))
            .and_then(|p| FileStat::of(Path::new(&p)));
        let ls_r = kpsewhich(&["--expand-path=$TEXMFDBS"])
            .map(|dirs| {
                std::env::split_paths(&dirs)
                    .filter_map(|d| {
                        let d = d.to_string_lossy();
                        FileStat::of(&Path::new(d.trim_start_matches('!')).join("ls-R"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        TexIdentity {
            lualatex: FileStat::of(&tl.lualatex),
            fmt,
            ls_r,
        }
    }

    /// Whether every recorded file still has its size and time. Never true without the engine.
    pub fn still_holds(&self) -> bool {
        let same = |f: &FileStat| FileStat::of(&f.path).as_ref() == Some(f);
        self.lualatex.as_ref().is_some_and(same)
            && self.fmt.as_ref().is_none_or(same)
            && self.ls_r.iter().all(same)
    }
}

/// The project's files other than the `.tex` texts a session tracks (images, `.bib`, data):
/// size and time of each, by `/`-separated path relative to the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputStats {
    /// False if an input was omitted or the walk was incomplete. Live results then flag stale context.
    pub complete: bool,
    pub files: BTreeMap<String, (u64, i64)>,
}

impl InputStats {
    /// Every regular file under `root` except those under `skip`, hidden files and folders (a
    /// name starting with `.`), and the paths in `tracked`. Stops after `cap` files.
    pub fn walk(
        root: &Path,
        skip: &[PathBuf],
        tracked: &BTreeSet<String>,
        cap: usize,
    ) -> InputStats {
        let mut st = InputStats {
            complete: true,
            files: BTreeMap::new(),
        };
        let mut dirs = vec![(root.to_path_buf(), String::new())];
        while let Some((dir, rel)) = dirs.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                st.complete = false;
                continue;
            };
            // The map already sorts keys. A partial walk never establishes freshness.
            for entry in rd {
                let Ok(e) = entry else {
                    st.complete = false;
                    continue;
                };
                let name = e.file_name().to_string_lossy().into_owned();
                let path = e.path();
                if name.starts_with('.') || skip.iter().any(|s| path.starts_with(s)) {
                    continue;
                }
                let r = if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                };
                let Ok(m) = std::fs::symlink_metadata(&path) else {
                    st.complete = false;
                    continue;
                };
                if m.is_symlink() {
                    // A linked directory may lead outside the project or back to an ancestor.
                    st.complete = false;
                } else if m.is_dir() {
                    dirs.push((path, r));
                } else if m.is_file() && !tracked.contains(&r) {
                    if st.files.len() >= cap {
                        st.complete = false;
                        return st;
                    }
                    st.files.insert(r, size_and_mtime(&m));
                }
            }
        }
        st
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rtex-identity-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn support_hash_changes_with_a_file() {
        let d = tmp("support");
        write(&d, "a.sty", "one");
        write(&d, "lua/b.lua", "two");
        let h0 = hash_tree(&d);
        write(&d, "a.sty", "onf");
        let h1 = hash_tree(&d);
        assert_ne!(h0, h1);
        write(&d, "a.sty", "one");
        assert_eq!(hash_tree(&d), h0);
        std::fs::rename(d.join("a.sty"), d.join("c.sty")).unwrap();
        assert_ne!(hash_tree(&d), h0);
    }

    #[test]
    fn walk_skips_hidden_build_and_tracked() {
        let d = tmp("walk");
        for f in ["main.tex", "fig.png", ".DS_Store", ".git/x", "build/rtex/y"] {
            write(&d, f, "x");
        }
        let tracked = BTreeSet::from(["main.tex".to_string()]);
        let w = InputStats::walk(&d, &[d.join("build/rtex")], &tracked, 100);
        assert!(w.complete);
        assert_eq!(w.files.keys().collect::<Vec<_>>(), vec!["fig.png"]);
    }

    #[cfg(unix)]
    #[test]
    fn walk_does_not_follow_directory_cycles() {
        let dir = tmp("links");
        write(&dir, "image.png", "test");
        std::os::unix::fs::symlink(&dir, dir.join("cycle")).unwrap();
        let stats = InputStats::walk(&dir, &[], &BTreeSet::new(), 10);
        assert!(!stats.complete);
        assert_eq!(stats.files.len(), 1);
    }

    #[test]
    fn walk_past_the_cap_is_incomplete() {
        let d = tmp("cap");
        for i in 0..5 {
            write(&d, &format!("f{i}.dat"), "x");
        }
        let w = InputStats::walk(&d, &[], &BTreeSet::new(), 3);
        assert!(!w.complete);
        assert_eq!(w.files.len(), 3);
    }

    #[test]
    fn walk_sees_a_changed_file() {
        let d = tmp("changed");
        write(&d, "fig.png", "one");
        let w0 = InputStats::walk(&d, &[], &BTreeSet::new(), 100);
        write(&d, "fig.png", "two");
        let f = std::fs::File::options()
            .write(true)
            .open(d.join("fig.png"))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        let w1 = InputStats::walk(&d, &[], &BTreeSet::new(), 100);
        assert_ne!(w0, w1);
    }

    #[test]
    fn tex_identity_detects_a_changed_file() {
        let d = tmp("tex");
        write(&d, "lualatex", "binary");
        write(&d, "lualatex.fmt", "format");
        let id = TexIdentity {
            lualatex: FileStat::of(&d.join("lualatex")),
            fmt: FileStat::of(&d.join("lualatex.fmt")),
            ls_r: vec![],
        };
        assert!(id.still_holds());
        write(&d, "lualatex.fmt", "format, rebuilt");
        assert!(!id.still_holds());
    }

    #[test]
    fn collect_finds_the_engine_format_and_databases() {
        let Ok(tl) = TexLive::discover() else {
            eprintln!("SKIP: no lualatex");
            return;
        };
        let id = TexIdentity::collect(&tl);
        assert!(id.lualatex.is_some() && id.fmt.is_some(), "{id:?}");
        assert!(!id.ls_r.is_empty(), "{id:?}");
        assert!(id.still_holds());
    }

    #[test]
    fn tex_identity_without_lualatex_never_holds() {
        let id = TexIdentity {
            lualatex: None,
            fmt: None,
            ls_r: vec![],
        };
        assert!(!id.still_holds());
    }

    #[test]
    fn identities_round_trip_through_json() {
        let d = tmp("json");
        write(&d, "f", "x");
        let id = TexIdentity {
            lualatex: FileStat::of(&d.join("f")),
            fmt: None,
            ls_r: vec![],
        };
        let back: TexIdentity = serde_json::from_str(&serde_json::to_string(&id).unwrap()).unwrap();
        assert_eq!(back, id);
    }
}
