//! Containers: environments that hold ordinary headings and paragraphs, which the segmenter keeps
//! as spans of their own. The `\begin` with its arguments is a span too, and so is the `\end`.

use super::{FileBuf, Span, SpanKind};
use crate::eligibility::group_end;

/// The containers without their starred forms, and their arguments: `m` in braces, `o` in
/// brackets (optional).
const CONTAINERS: &[(&str, &str)] = &[
    ("appendices", ""),
    ("subappendices", ""),
    // setspace
    ("spacing", "m"),
    ("singlespace", ""),
    ("onehalfspace", ""),
    ("doublespace", ""),
    ("multicols", "moo"),
    ("sloppypar", ""),
    ("landscape", ""),
    ("adjustwidth", "mm"),
    ("linenumbers", "o"),
    ("CJK", "omm"),
    ("otherlanguage", "om"),
];

/// Containers that do not end the paragraph they are in: they may also hold a few words of one.
const INLINE: &[&str] = &["CJK", "otherlanguage"];

fn base(name: &str) -> &str {
    name.strip_suffix('*').unwrap_or(name)
}

pub(super) fn is_container(name: &str) -> bool {
    CONTAINERS.iter().any(|(n, _)| *n == base(name))
}

/// Whether the container `name` holds words of a paragraph when text comes before its `\begin`
/// or after it on the line.
pub(super) fn is_inline(name: &str) -> bool {
    INLINE.contains(&base(name))
}

/// Whether the line `text` starts with is the `\end` of a container that leaves the paragraph open.
pub(super) fn ends_inline(text: &str) -> bool {
    let name = text.trim_start_matches([' ', '\t']).strip_prefix("\\end{");
    name.and_then(|name| name.split_once('}'))
        .is_some_and(|(name, _)| is_container(name) && is_inline(name))
}

/// The length of the arguments of the container `name` at the start of `text`, one line; None
/// when they are not all there.
pub(super) fn arguments(name: &str, text: &str) -> Option<usize> {
    let (_, signature) = CONTAINERS.iter().find(|(n, _)| *n == base(name))?;
    let mut end = 0;
    for argument in signature.chars() {
        let at = end + (text[end..].len() - text[end..].trim_start().len());
        match (argument, text[at..].chars().next()) {
            ('m', Some('{')) | ('o', Some('[')) => end = group_end(text.as_bytes(), at)?,
            ('m', _) => return None,
            _ => {}
        }
    }
    Some(end)
}

impl FileBuf {
    /// The span is the `\begin` or the `\end` of a container: the text on its other side is set
    /// otherwise.
    pub(crate) fn is_container_mark(&self, span: &Span) -> bool {
        let text = self.text[span.range.clone()].trim_start();
        let name = ["\\begin{", "\\end{"]
            .iter()
            .find_map(|command| text.strip_prefix(command)?.split_once('}'));
        span.kind == SpanKind::Env && name.is_some_and(|(name, _)| is_container(name))
    }
}
