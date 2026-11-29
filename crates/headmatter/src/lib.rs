//! Zero-copy frontmatter splitting.
//!
//! A *frontmatter* (or *headmatter*) is a metadata block at the very top of a
//! document, fenced by a delimiter line. This crate does one thing: it locates
//! that block and hands back the two halves **as slices of the input**, with
//! byte offsets so callers can map the result back onto the original file.
//!
//! ```
//! let doc = "---\nname: demo\n---\n# Title\n";
//!
//! let matter = headmatter::split(doc)?;
//! assert_eq!(matter.kind(), Some(headmatter::Kind::Yaml));
//! assert_eq!(matter.meta(), "name: demo\n");
//! assert_eq!(matter.body(), "# Title\n");
//! assert_eq!(matter.body_offset(), 19);
//! # Ok::<(), headmatter::Error>(())
//! ```
//!
//! [`Matter::meta`] is the raw text between the fences and [`Matter::yaml`]
//! deserializes it through `yaml_serde`; [`parse`] does both in one call when
//! the body is wanted too. TOML frontmatter stays with the caller, since no
//! TOML parser is pulled in.
//!
//! # What counts as frontmatter
//!
//! The opening fence must be the document's first line — a leading UTF-8 BOM is
//! allowed and skipped — and must be exactly `---` (YAML) or `+++` (TOML) with
//! nothing after it but a line ending. The block ends at the next `---` (or
//! `...`, the documented YAML end marker) respectively `+++` line.
//!
//! Deliberate omissions, all in service of the single job:
//!
//! - **No JSON frontmatter.** It has no line delimiter, so finding its end
//!   needs a real brace scanner, and `{`-prefixed documents are vanishingly
//!   rare next to the line-fenced formats.
//! - **No writing.** [`Matter`] borrows from the input, so round-tripping is
//!   string formatting at the call site; this crate never has to decide how
//!   comments, quoting or line endings survive an edit.
//! - **No schema.** Validating `name` or `allowed-tools` belongs to the format
//!   that defines them, not here.
//! - **No trimming.** The body starts immediately after the closing fence line,
//!   blank lines included, so [`Matter::body`] is byte-identical to the input
//!   tail.

use std::fmt;

const BOM: &str = "\u{feff}";

/// The frontmatter format implied by the document's opening fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// YAML frontmatter, fenced by `---` and closed by `---` or `...`.
    Yaml,
    /// TOML frontmatter, fenced by `+++` and closed by `+++`.
    Toml,
}

/// A document split into metadata and body.
///
/// Both halves are sub-slices of the input and carry their own byte offsets,
/// so the split allocates nothing and stays valid for the input's lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Matter<'a> {
    kind: Option<Kind>,
    meta: &'a str,
    meta_offset: usize,
    body: &'a str,
    body_offset: usize,
}

impl<'a> Matter<'a> {
    /// The detected format, or `None` when the document has no frontmatter.
    pub fn kind(&self) -> Option<Kind> {
        self.kind
    }

    /// The raw text between the fences, line endings included.
    ///
    /// Empty when there is no frontmatter, and also for an empty block
    /// (`---\n---\n`), which is why [`Self::kind`] is the way to tell the two
    /// apart.
    pub fn meta(&self) -> &'a str {
        self.meta
    }

    /// Byte offset of [`Self::meta`] within the input.
    pub fn meta_offset(&self) -> usize {
        self.meta_offset
    }

    /// Everything after the closing fence line.
    ///
    /// Blank lines directly after the fence belong to the body. Without any
    /// frontmatter this is the whole document, BOM included, and
    /// [`Self::body_offset`] is `0`.
    pub fn body(&self) -> &'a str {
        self.body
    }

    /// Byte offset of [`Self::body`] within the input.
    pub fn body_offset(&self) -> usize {
        self.body_offset
    }

    fn plain(src: &'a str) -> Self {
        Self { kind: None, meta: "", meta_offset: 0, body: src, body_offset: 0 }
    }
}

/// YAML deserialization.
impl<'a> Matter<'a> {
    /// Deserialize the metadata block as YAML into `T`.
    ///
    /// The block is handed to [`yaml_serde::from_str`] exactly as it appears
    /// in the document, so block scalars, anchors, comments and quoting behave
    /// the way they do in any other YAML file.
    ///
    /// # Errors
    ///
    /// Returns [`yaml_serde::Error`] when the block is not valid YAML, or is
    /// valid YAML that does not fit `T`. A document without frontmatter has an
    /// empty block, which YAML reads as `null` rather than as a mapping, so
    /// deserializing one straight into a struct fails: check [`Matter::kind`]
    /// first when a missing block is a normal case.
    ///
    /// # Examples
    ///
    /// ```
    /// use serde::Deserialize;
    ///
    /// #[derive(Deserialize)]
    /// struct Skill {
    ///     name: String,
    ///     description: String,
    /// }
    ///
    /// let doc = "---\nname: demo\ndescription: |\n  Says hi.\n---\n# Title\n";
    /// let matter = headmatter::split(doc)?;
    /// let skill: Skill = matter.yaml()?;
    ///
    /// assert_eq!(skill.name, "demo");
    /// assert_eq!(skill.description, "Says hi.\n");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn yaml<T>(&self) -> Result<T, yaml_serde::Error>
    where
        T: serde::de::DeserializeOwned,
    {
        yaml_serde::from_str(self.meta)
    }
}

/// How to treat an opening fence that is never closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Unclosed {
    /// Report [`Error::Unclosed`]. This is the default.
    #[default]
    Error,
    /// Treat the whole document as body, as if it had no frontmatter.
    ///
    /// The right choice for arbitrary Markdown, where a leading `---` is a
    /// thematic break rather than a fence.
    AsBody,
}

/// Knobs for [`split_with`].
///
/// ```
/// use headmatter::{Options, Unclosed, split_with};
///
/// let doc = "---\n\n# Title\n";
/// assert!(headmatter::split(doc).is_err());
///
/// let matter = split_with(doc, Options { unclosed: Unclosed::AsBody, ..Options::default() })?;
/// assert_eq!(matter.kind(), None);
/// assert_eq!(matter.body(), doc);
/// # Ok::<(), headmatter::Error>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Behaviour for an unterminated opening fence.
    pub unclosed: Unclosed,
    /// Accept blank lines before the opening fence.
    ///
    /// Defaults to `false`. Like Jekyll and Hugo, frontmatter has to start on
    /// the first line; otherwise every `---` thematic break further down could
    /// be mistaken for a fence.
    pub allow_leading_blank_lines: bool,
}

/// Everything that can go wrong while reading frontmatter.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The opening fence was never closed.
    Unclosed {
        /// Byte offset of the fence. The line number is
        /// `src[..offset].matches('\n').count() + 1`.
        offset: usize,
    },
    /// The metadata block is not valid YAML, or does not match the target
    /// type.
    Yaml(yaml_serde::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unclosed { offset } => {
                write!(f, "frontmatter fence is never closed (byte offset {offset})")
            },
            Self::Yaml(err) => write!(f, "invalid YAML frontmatter: {err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unclosed { .. } => None,
            Self::Yaml(err) => Some(err),
        }
    }
}

impl From<yaml_serde::Error> for Error {
    fn from(err: yaml_serde::Error) -> Self {
        Self::Yaml(err)
    }
}

/// Split a document using [`Options::default`].
pub fn split(src: &str) -> Result<Matter<'_>, Error> {
    split_with(src, Options::default())
}

/// Split a document into frontmatter and body.
///
/// # Errors
///
/// Returns [`Error::Unclosed`] when the opening fence has no matching closing
/// line and [`Options::unclosed`] is [`Unclosed::Error`].
pub fn split_with(src: &str, options: Options) -> Result<Matter<'_>, Error> {
    let mut pos = if src.starts_with(BOM) { BOM.len() } else { 0 };

    if options.allow_leading_blank_lines {
        while pos < src.len() {
            let (line, next) = line_at(src, pos);
            if !line.is_empty() {
                break;
            }
            pos = next.unwrap_or(src.len());
        }
    }

    let (opening, next) = line_at(src, pos);
    let kind = match opening {
        "---" => Kind::Yaml,
        "+++" => Kind::Toml,
        _ => return Ok(Matter::plain(src)),
    };

    let Some(mut cursor) = next else {
        return unterminated(src, options, pos);
    };
    let meta_start = cursor;

    loop {
        let (line, next) = line_at(src, cursor);
        let closed = match kind {
            Kind::Yaml => line == "---" || line == "...",
            Kind::Toml => line == "+++",
        };
        if closed {
            let body_offset = next.unwrap_or(src.len());
            return Ok(Matter {
                kind: Some(kind),
                meta: &src[meta_start..cursor],
                meta_offset: meta_start,
                body: &src[body_offset..],
                body_offset,
            });
        }
        match next {
            Some(next) => cursor = next,
            None => return unterminated(src, options, pos),
        }
    }
}

/// Split a document and deserialize its frontmatter as YAML in one step.
///
/// The body is returned alongside the value, so a caller that only wants the
/// metadata can drop it.
///
/// # Errors
///
/// [`Error::Unclosed`] when the opening fence has no closing line, and
/// [`Error::Yaml`] when the block is not valid YAML or does not fit `T`.
///
/// # Examples
///
/// ```
/// use serde::Deserialize;
///
/// #[derive(Deserialize)]
/// struct Skill {
///     name: String,
/// }
///
/// let doc = "---\nname: demo\n---\n# Title\n";
/// let (skill, body) = headmatter::parse::<Skill>(doc)?;
///
/// assert_eq!(skill.name, "demo");
/// assert_eq!(body, "# Title\n");
/// # Ok::<(), headmatter::Error>(())
/// ```
pub fn parse<T>(src: &str) -> Result<(T, &str), Error>
where
    T: serde::de::DeserializeOwned,
{
    let matter = split(src)?;

    Ok((matter.yaml()?, matter.body()))
}

fn unterminated(src: &str, options: Options, offset: usize) -> Result<Matter<'_>, Error> {
    match options.unclosed {
        Unclosed::Error => Err(Error::Unclosed { offset }),
        Unclosed::AsBody => Ok(Matter::plain(src)),
    }
}

/// The line starting at `pos` without its terminator, plus the offset where the
/// next line begins (`None` on the last line).
fn line_at(src: &str, pos: usize) -> (&str, Option<usize>) {
    let rest = &src[pos..];
    match rest.find('\n') {
        Some(i) => {
            let raw = &rest[..i];
            (raw.strip_suffix('\r').unwrap_or(raw), Some(pos + i + 1))
        },
        None => (rest.strip_suffix('\r').unwrap_or(rest), None),
    }
}
