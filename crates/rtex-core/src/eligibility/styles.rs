//! The classes and packages a text loads, and the ones a project keeps beside its sources.

use super::lex::*;
use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;

/// How many local files are read: a template has a few.
const MAX_FILES: usize = 16;

/// Commands that load a class or packages, with the extension of what they load.
const COMMANDS: [(&str, &str); 6] = [
    ("\\usepackage", "sty"),
    ("\\RequirePackage", "sty"),
    ("\\RequirePackageWithOptions", "sty"),
    ("\\documentclass", "cls"),
    ("\\LoadClass", "cls"),
    ("\\LoadClassWithOptions", "cls"),
];

/// `\usepackage[options]{names}` and the like.
pub(super) struct Load {
    extension: &'static str,
    /// The keys, without their values.
    pub(super) options: Vec<String>,
    pub(super) names: Vec<String>,
}

/// The entries of a comma-separated list.
fn entries(list: &str) -> impl Iterator<Item = &str> {
    top_level_split(list, ',').into_iter().map(str::trim)
}

/// What `text` (without comments) loads.
pub(super) fn loads(text: &str) -> Vec<Load> {
    let mut out = Vec::new();
    for (command, extension) in COMMANDS {
        for (at, _) in text.match_indices(command) {
            let mut rest = text[at + command.len()..].trim_start();
            let options = optional_arg(rest);
            rest = rest[options.map_or(0, |o| o.len() + 2)..].trim_start();
            if !rest.starts_with('{') {
                continue; // `\RequirePackageWithOptions` for `\RequirePackage`
            }
            let Some(end) = group_end(rest.as_bytes(), 0) else {
                continue;
            };
            let key = |o: &str| o.split('=').next().unwrap_or_default().trim().to_string();
            let names = entries(&rest[1..end - 1]).filter(|n| !n.is_empty());
            out.push(Load {
                extension,
                options: entries(options.unwrap_or_default()).map(key).collect(),
                names: names.map(str::to_string).collect(),
            });
        }
    }
    out
}

/// A class or package file of the project.
pub(super) struct LocalStyle {
    pub(super) name: String,
    /// Without comments.
    pub(super) text: String,
}

/// The files in `folders` that `text` loads, and the ones those load.
pub(super) fn local_styles(text: &str, folders: &[PathBuf]) -> Vec<LocalStyle> {
    let mut seen = BTreeSet::new();
    let mut found: Vec<LocalStyle> = Vec::new();
    let mut queue: VecDeque<Load> = loads(text).into();
    while let Some(load) = queue.pop_front() {
        for name in load.names {
            let file = format!("{name}.{}", load.extension);
            let wanted = crate::paths::inside_project(&file) && seen.insert(file.clone());
            if !wanted || found.len() == MAX_FILES {
                continue;
            }
            let mut read = folders.iter().map(|dir| std::fs::read(dir.join(&file)));
            if let Some(Ok(bytes)) = read.find(|r| r.is_ok()) {
                // (an old class may be in Latin-1)
                let text = strip_comments(&String::from_utf8_lossy(&bytes));
                queue.extend(loads(&text));
                found.push(LocalStyle { name, text });
            }
        }
    }
    found
}
