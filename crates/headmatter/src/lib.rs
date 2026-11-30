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
//! `Matter::meta` is the raw text between the fences. Deserializing it is one
//! call — `Matter::yaml()` or `Matter::toml()`, or `parse()` for the split plus
//! the right parser in one go — and each of those sits behind a Cargo feature.
//! Reading and writing files is the same split and the same parsers, wrapped in
//! `tokio::fs`. `read()` hands back a `Document` that keeps the path it came
//! from next to the metadata and the body, so a caller that collects documents
//! and processes them later still knows each one's origin.
//!
//! # Cargo features
//!
//! Splitting has no dependencies and is always available. Deserialization is
//! opt-in, one feature per format, with `yaml` on by default:
//!
//! | Feature | Adds                                                | Pulls in     |
//! |---------|-----------------------------------------------------|--------------|
//! | `yaml`  | `Matter::yaml()`, `Error::Yaml`                     | `yaml_serde` |
//! | `toml`  | `Matter::toml()`, `Error::Toml`                     | `toml`       |
//! | `tokio` | `read()`, `write()`, `Document`, `Error::Io`         | `tokio`      |
//!
//! `parse()` needs at least one parser, and follows the fence; a fence whose
//! parser is not compiled in fails with `Error::Unsupported` rather than being
//! read by the wrong parser. `tokio` adds async file I/O on top of either
//! parser. With no features at all the crate is `split()`, `Options` and byte
//! offsets only:
//!
//! ```toml
//! headmatter = { version = "0.3", default-features = false }
//! headmatter = { version = "0.3", features = ["toml", "tokio"] }
//! ```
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
//! - **No comment-preserving edits.** `write()` composes a fresh block out of a
//!   serialized value, so comments, quoting and key order of a file that was
//!   read earlier do not survive it. [`Matter`] borrows from the input, and a
//!   caller that needs fidelity edits text it already has.
//! - **No schema.** Validating `name` or `allowed-tools` belongs to the format
//!   that defines them, not here.
//! - **No trimming.** The body starts immediately after the closing fence line,
//!   blank lines included, so [`Matter::body`] is byte-identical to the input
//!   tail.

#[cfg(feature = "tokio")]
mod io;

use std::fmt;

#[cfg(feature = "tokio")]
pub use io::{Document, read, write};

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
#[cfg(feature = "yaml")]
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

/// TOML deserialization.
#[cfg(feature = "toml")]
impl<'a> Matter<'a> {
    /// Deserialize the metadata block as TOML into `T`.
    ///
    /// The block is handed to [`toml::from_str`] exactly as it appears in the
    /// document. Nothing checks that the block came from a `+++` fence: the
    /// caller picks the parser, [`Matter::kind`] tells it which one the fence
    /// implies.
    ///
    /// # Errors
    ///
    /// Returns [`toml::de::Error`] when the block is not valid TOML, or is
    /// valid TOML that does not fit `T`. Unlike YAML, an empty block is valid
    /// TOML and yields a table with no keys, so deserializing one succeeds for
    /// a `T` whose fields are all `Option`s or `#[serde(default)]`.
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
    /// let doc = "+++\nname = \"demo\"\ndescription = \"Says hi.\"\n+++\n# Title\n";
    /// let matter = headmatter::split(doc)?;
    /// let skill: Skill = matter.toml()?;
    ///
    /// assert_eq!(skill.name, "demo");
    /// assert_eq!(skill.description, "Says hi.");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn toml<T>(&self) -> Result<T, toml::de::Error>
    where
        T: serde::de::DeserializeOwned,
    {
        toml::from_str(self.meta)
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
    #[cfg(feature = "yaml")]
    Yaml(yaml_serde::Error),
    /// The metadata block is not valid TOML, or does not match the target
    /// type.
    #[cfg(feature = "toml")]
    Toml(toml::de::Error),
    /// The document's fence names a format whose parser feature is off.
    ///
    /// Returned by `parse()` for a `+++` block when the `toml` feature is
    /// disabled, and for every other block when `yaml` is: the split worked,
    /// but this build carries no parser for that block. Enable both features
    /// to make `parse()` format-agnostic. `read()` and `write()` report it the
    /// same way when the parser or serializer for the block is off.
    #[cfg(any(feature = "yaml", feature = "toml", feature = "tokio"))]
    Unsupported(Kind),
    /// The metadata could not be serialized as TOML.
    ///
    /// The counterpart of `Error::Toml` for writing; YAML serialization
    /// failures reuse `Error::Yaml`, since `yaml_serde` has one error type
    /// for both directions.
    #[cfg(all(feature = "toml", feature = "tokio"))]
    TomlSer(toml::ser::Error),
    /// The file could not be read or written.
    #[cfg(feature = "tokio")]
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unclosed { offset } => {
                write!(f, "frontmatter fence is never closed (byte offset {offset})")
            },
            #[cfg(feature = "yaml")]
            Self::Yaml(err) => write!(f, "invalid YAML frontmatter: {err}"),
            #[cfg(feature = "toml")]
            Self::Toml(err) => write!(f, "invalid TOML frontmatter: {err}"),
            #[cfg(any(feature = "yaml", feature = "toml", feature = "tokio"))]
            Self::Unsupported(kind) => match kind {
                Kind::Yaml => write!(f, "YAML frontmatter needs the `yaml` feature"),
                Kind::Toml => write!(f, "TOML frontmatter needs the `toml` feature"),
            },
            #[cfg(all(feature = "toml", feature = "tokio"))]
            Self::TomlSer(err) => write!(f, "cannot serialize TOML frontmatter: {err}"),
            #[cfg(feature = "tokio")]
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unclosed { .. } => None,
            #[cfg(feature = "yaml")]
            Self::Yaml(err) => Some(err),
            #[cfg(feature = "toml")]
            Self::Toml(err) => Some(err),
            #[cfg(any(feature = "yaml", feature = "toml", feature = "tokio"))]
            Self::Unsupported(_) => None,
            #[cfg(all(feature = "toml", feature = "tokio"))]
            Self::TomlSer(err) => Some(err),
            #[cfg(feature = "tokio")]
            Self::Io(err) => Some(err),
        }
    }
}

#[cfg(feature = "yaml")]
impl From<yaml_serde::Error> for Error {
    fn from(err: yaml_serde::Error) -> Self {
        Self::Yaml(err)
    }
}

#[cfg(feature = "toml")]
impl From<toml::de::Error> for Error {
    fn from(err: toml::de::Error) -> Self {
        Self::Toml(err)
    }
}

#[cfg(all(feature = "toml", feature = "tokio"))]
impl From<toml::ser::Error> for Error {
    fn from(err: toml::ser::Error) -> Self {
        Self::TomlSer(err)
    }
}

#[cfg(feature = "tokio")]
impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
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

/// Split a document and deserialize its frontmatter in one step.
///
/// The parser follows the fence: a `+++` block goes through `Matter::toml()`,
/// everything else through `Matter::yaml()` — a document without frontmatter
/// included, whose empty block YAML reads as `null`. A block whose parser
/// feature is off is reported as [`Error::Unsupported`] instead of being handed
/// to the other parser.
///
/// Requires the `yaml` or `toml` feature; without either, this function does not
/// exist.
///
/// The body is returned alongside the value, so a caller that only wants the
/// metadata can drop it.
///
/// # Errors
///
/// [`Error::Unclosed`] when the opening fence has no closing line,
/// [`Error::Unsupported`] when this build has no parser for the fence's format,
/// and `Error::Yaml` / `Error::Toml` when the block is not valid in its format
/// or does not fit `T`.
///
/// # Examples
///
/// ```
/// # #[cfg(feature = "yaml")]
/// # fn demo() -> Result<(), headmatter::Error> {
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
/// # Ok(())
/// # }
/// ```
#[cfg(any(feature = "yaml", feature = "toml"))]
pub fn parse<T>(src: &str) -> Result<(T, &str), Error>
where
    T: serde::de::DeserializeOwned,
{
    let matter = split(src)?;

    let value = match matter.kind() {
        Some(Kind::Toml) => parse_toml(&matter)?,
        Some(Kind::Yaml) | None => parse_yaml(&matter)?,
    };

    Ok((value, matter.body()))
}

#[cfg(feature = "toml")]
pub(crate) fn parse_toml<T>(matter: &Matter<'_>) -> Result<T, Error>
where
    T: serde::de::DeserializeOwned,
{
    Ok(matter.toml()?)
}

#[cfg(all(not(feature = "toml"), any(feature = "yaml", feature = "tokio")))]
pub(crate) fn parse_toml<T>(_matter: &Matter<'_>) -> Result<T, Error>
where
    T: serde::de::DeserializeOwned,
{
    Err(Error::Unsupported(Kind::Toml))
}

#[cfg(feature = "yaml")]
pub(crate) fn parse_yaml<T>(matter: &Matter<'_>) -> Result<T, Error>
where
    T: serde::de::DeserializeOwned,
{
    Ok(matter.yaml()?)
}

#[cfg(all(not(feature = "yaml"), any(feature = "toml", feature = "tokio")))]
pub(crate) fn parse_yaml<T>(_matter: &Matter<'_>) -> Result<T, Error>
where
    T: serde::de::DeserializeOwned,
{
    Err(Error::Unsupported(Kind::Yaml))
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
