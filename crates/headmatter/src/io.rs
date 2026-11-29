//! File I/O on top of [`split`] and the parsers.
//!
//! `read()` returns a [`Document`] with the metadata already deserialized,
//! `write()` composes a fresh document and puts it on disk. The whole module is
//! gated on the `tokio` feature; a format feature is needed to succeed, not to
//! compile, so a block whose parser or serializer is missing is reported as
//! [`Error::Unsupported`] instead.

use std::path::Path;

use crate::{Error, Kind, parse_toml, parse_yaml, split};

/// A document read from a file: metadata already deserialized, plus the body.
///
/// Returned by [`read`]. The body is owned because the file's contents are
/// dropped once the metadata has been deserialized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document<T> {
    value: T,
    body: String,
}

impl<T> Document<T> {
    /// The deserialized metadata.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// Everything after the closing fence line, as it was in the file.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Consume the document, returning the metadata and the body.
    pub fn into_parts(self) -> (T, String) {
        (self.value, self.body)
    }
}

/// Read a file and deserialize its frontmatter in one step.
///
/// The async counterpart of `parse()`: same fence dispatch, same errors, plus
/// [`Error::Io`] for the read itself. The fence's parser has to be compiled in
/// as well, or the block is reported as [`Error::Unsupported`].
///
/// # Errors
///
/// [`Error::Io`] when the file cannot be read, [`Error::Unclosed`] when the
/// opening fence has no closing line, and whatever `parse()` reports for the
/// block itself.
///
/// # Examples
///
/// ```no_run
/// # use serde::Deserialize;
/// # #[derive(Deserialize)]
/// # struct Skill { name: String }
/// # async fn demo() -> Result<(), headmatter::Error> {
/// let doc = headmatter::read::<Skill>("SKILL.md").await?;
///
/// let (skill, body) = doc.into_parts();
/// assert_eq!(skill.name, "demo");
/// # Ok(())
/// # }
/// ```
pub async fn read<T>(path: impl AsRef<Path>) -> Result<Document<T>, Error>
where
    T: serde::de::DeserializeOwned,
{
    let text = tokio::fs::read_to_string(path).await?;
    let matter = split(&text)?;

    let value = match matter.kind() {
        Some(Kind::Toml) => parse_toml(&matter)?,
        Some(Kind::Yaml) | None => parse_yaml(&matter)?,
    };

    Ok(Document { value, body: matter.body().to_owned() })
}

/// Serialize metadata into a document and write it to a file.
///
/// The block is composed from scratch — the fence matching `kind`, the
/// serialized value, the closing fence, then `body` verbatim — so this writes
/// documents built in memory rather than rewriting existing ones: comments,
/// quoting and key order of a file that was read earlier do not survive.
///
/// Needs the `tokio` feature; the serializer for `kind` has to be compiled in
/// too, which is this function's only use of the `yaml` and `toml` features.
/// The format that is off fails with [`Error::Unsupported`].
///
/// # Errors
///
/// [`Error::Io`] when the file cannot be written,
/// [`Error::Unsupported`] when this build has no serializer for `kind`, and
/// `Error::Yaml` / `Error::TomlSer` when the value cannot be represented in
/// that format.
///
/// # Examples
///
/// ```no_run
/// # use serde::Serialize;
/// # #[derive(Serialize)]
/// # struct Skill { name: String }
/// # async fn demo(skill: Skill) -> Result<(), headmatter::Error> {
/// headmatter::write("SKILL.md", headmatter::Kind::Yaml, &skill, "# Title\n").await?;
/// # Ok(())
/// # }
/// ```
pub async fn write<T>(
    path: impl AsRef<Path>,
    kind: Kind,
    value: &T,
    body: &str,
) -> Result<(), Error>
where
    T: serde::Serialize + ?Sized,
{
    let text = compose(kind, value, body)?;
    tokio::fs::write(path, text).await?;
    Ok(())
}

/// Build the document text [`write`] puts on disk.
fn compose<T>(kind: Kind, value: &T, body: &str) -> Result<String, Error>
where
    T: serde::Serialize + ?Sized,
{
    let (fence, block) = match kind {
        Kind::Yaml => ("---", serialize_yaml(value)?),
        Kind::Toml => ("+++", serialize_toml(value)?),
    };

    let mut out = String::with_capacity(block.len() + body.len() + 8);
    out.push_str(fence);
    out.push('\n');
    if !block.is_empty() {
        out.push_str(block.trim_end_matches('\n'));
        out.push('\n');
    }
    out.push_str(fence);
    out.push('\n');
    out.push_str(body);
    Ok(out)
}

#[cfg(feature = "yaml")]
fn serialize_yaml<T>(value: &T) -> Result<String, Error>
where
    T: serde::Serialize + ?Sized,
{
    Ok(yaml_serde::to_string(value)?)
}

#[cfg(not(feature = "yaml"))]
fn serialize_yaml<T>(_value: &T) -> Result<String, Error>
where
    T: serde::Serialize + ?Sized,
{
    Err(Error::Unsupported(Kind::Yaml))
}

#[cfg(feature = "toml")]
fn serialize_toml<T>(value: &T) -> Result<String, Error>
where
    T: serde::Serialize + ?Sized,
{
    Ok(toml::to_string(value)?)
}

#[cfg(not(feature = "toml"))]
fn serialize_toml<T>(_value: &T) -> Result<String, Error>
where
    T: serde::Serialize + ?Sized,
{
    Err(Error::Unsupported(Kind::Toml))
}
