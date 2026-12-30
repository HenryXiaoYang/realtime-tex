//! Units typeset from a file that is not part of the source: a table of contents or a listing
//! belongs to the span whose command reads the file.

use super::install::project_file;
use super::SnapshotSpan;
use crate::document::ParaId;
use crate::eligibility::{group_end, strip_comments};
use std::collections::HashMap;

/// Commands that typeset an auxiliary file, by its extension.
const CONTENTS: [(&str, &str); 3] = [
    ("toc", "\\tableofcontents"),
    ("lof", "\\listoffigures"),
    ("lot", "\\listoftables"),
];

/// Commands that typeset a file line by line, with the number of arguments before its name.
const LISTINGS: [(&str, usize); 3] = [
    ("\\lstinputlisting", 0),
    ("\\VerbatimInput", 0),
    ("\\inputminted", 1),
];

/// The span that reads each such file; None for one that several spans read.
pub(super) struct ReadFiles(HashMap<String, Option<ParaId>>);

impl ReadFiles {
    pub(super) fn of(snapshot: &[SnapshotSpan]) -> ReadFiles {
        let mut readers: HashMap<String, Option<ParaId>> = HashMap::new();
        for span in snapshot {
            let text = strip_comments(&span.text);
            let contents = CONTENTS
                .iter()
                .filter(|(_, command)| text.contains(command));
            let contents = contents.map(|(extension, _)| extension.to_string());
            for file in contents.chain(listed_files(&text)) {
                readers
                    .entry(file)
                    .and_modify(|id| *id = id.filter(|id| *id == span.id))
                    .or_insert(Some(span.id));
            }
        }
        // a listing of a source file: its units have spans of their own
        for span in snapshot {
            readers.remove(&span.file);
        }
        ReadFiles(readers)
    }

    /// The one span that reads `file`.
    pub(super) fn reader(&self, file: &str) -> Option<ParaId> {
        let extension = file.rsplit('.').next().unwrap_or_default();
        let key = if CONTENTS.iter().any(|(e, _)| *e == extension) {
            extension
        } else {
            file
        };
        *self.0.get(key)?
    }
}

/// The files the listing commands in `text` name.
fn listed_files(text: &str) -> Vec<String> {
    let arguments = LISTINGS.iter().flat_map(|(command, before)| {
        text.match_indices(command)
            .filter_map(move |(at, _)| argument(&text[at + command.len()..], *before))
    });
    arguments.map(|file| project_file(file.trim())).collect()
}

/// The braced argument after `skip` others at the start of `text`, where a command's star and
/// options may come first.
fn argument(text: &str, skip: usize) -> Option<&str> {
    let mut rest = text.trim_start_matches('*').trim_start();
    if rest.starts_with('[') {
        rest = rest[group_end(rest.as_bytes(), 0)?..].trim_start();
    }
    for _ in 0..skip {
        rest.strip_prefix('{')?;
        rest = rest[group_end(rest.as_bytes(), 0)?..].trim_start();
    }
    rest.strip_prefix('{')?;
    Some(&rest[1..group_end(rest.as_bytes(), 0)? - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_one_span_that_reads_it() {
        let texts = [
            "\\tableofcontents",
            "\\lstinputlisting[caption={a [b]}]{code/a.py} \\inputminted{python}{b.py}",
            "% \\listoffigures \\lstinputlisting{c.py}\n\\VerbatimInput{twice.txt}",
            "\\VerbatimInput*{./twice.txt} \\lstinputlistingx{d.py} \\lstinputlisting{main.tex}",
        ];
        let spans = texts.iter().zip(1..).map(|(text, id)| SnapshotSpan {
            id: ParaId(id),
            file: "main.tex".into(),
            first_line: 1,
            last_line: 1,
            last_revision: 1,
            background_only: true,
            shape: None,
            text: text.to_string(),
        });
        let files = ReadFiles::of(&spans.collect::<Vec<_>>());
        assert_eq!(files.reader("main.toc"), Some(ParaId(1)));
        assert_eq!(files.reader("code/a.py"), Some(ParaId(2)));
        assert_eq!(files.reader("b.py"), Some(ParaId(2)));
        for file in [
            "main.lof",
            "c.py",
            "twice.txt",
            "d.py",
            "main.bbl",
            "main.tex",
        ] {
            assert_eq!(files.reader(file), None, "{file}");
        }
    }
}
