# headmatter

Zero-copy frontmatter splitting: separate a document's metadata block from its body without allocating, copying, or
assuming a metadata format.

The crate does one thing. It finds the fenced block at the top of a document and returns the two halves as slices of the
input, each with the byte offset where it starts in the original buffer. `meta()` is the raw text between the fences;
turning it into a struct is one call, `Matter::yaml()`, or your own parser if you prefer.

```toml
[dependencies]
headmatter = "0.1"
```

Requires Rust 1.85+ (edition 2024). Dependencies: `yaml_serde` and `serde`.

## Splitting

```rust
let doc = "---\nname: demo\ntools: [read, write]\n---\n# Title\n\nBody.\n";

let matter = headmatter::split(doc).expect("frontmatter is closed");

assert_eq!(matter.kind(), Some(headmatter::Kind::Yaml));
assert_eq!(matter.meta(), "name: demo\ntools: [read, write]\n");
assert_eq!(matter.body(), "# Title\n\nBody.\n");
assert_eq!(matter.body_offset(), 40);
```

`Matter<'a>` borrows from the document, so a split is one pass over the header and zero allocations. Both halves carry
their offset, so a position inside `meta()` can be reported as a position inside the original file:

```rust
let line = doc[..matter.meta_offset() + error_offset].matches('\n').count() + 1;
```

## Parsing YAML

YAML is what frontmatter usually is, so `parse` splits the document and deserializes the block in one call:

```rust
use serde::Deserialize;

#[derive(Deserialize)]
struct Skill {
    name: String,
    description: String,
    #[serde(default, rename = "allowed-tools")]
    allowed_tools: Vec<String>,
}

let doc = std::fs::read_to_string("SKILL.md")?;
let (skill, body) = headmatter::parse::<Skill>(&doc)?;
```

When the offsets or the untouched block are needed as well, do the two steps yourself:

```rust
let matter = headmatter::split(&doc)?;
let skill: Skill = matter.yaml()?;   // the fenced block, as YAML
let body = matter.body();            // the Markdown that follows
```

The block is handed to `yaml_serde::from_str` untouched, so block scalars, anchors, comments and quoting behave
exactly as they do in any other YAML document. `Matter::yaml()` reports `yaml_serde::Error` directly, while `parse`
wraps it in this crate's `Error::Yaml` next to `Error::Unclosed`, so both failure modes share one type.

A document with no frontmatter has an empty block, which YAML reads as `null`, so deserializing one straight into a
struct fails. Check `kind()` first when a missing block is a normal case:

```rust
let matter = headmatter::split(&doc)?;
let skill: Option<Skill> = match matter.kind() {
    Some(headmatter::Kind::Yaml) => Some(matter.yaml()?),
    _ => None,
};
```

TOML frontmatter (`+++`) stays with the caller: the `toml` crate already reads a `&str`, and there is no reason for
this crate to pick a TOML library on your behalf.

## What counts as frontmatter

| Rule           | Behaviour                                                                                                                   |
|----------------|-----------------------------------------------------------------------------------------------------------------------------|
| Opening fence  | Must be the first line. A leading UTF-8 BOM is skipped.                                                                     |
| Fence text     | Exactly `---` (YAML) or `+++` (TOML), with nothing after it but a line ending. `--- ` with a trailing space is not a fence. |
| Closing fence  | `---` or `...` for YAML, `+++` for TOML. Fences do not mix: a `+++` opener is not closed by `---`.                          |
| Line endings   | `\n` and `\r\n`, mixed within one document if need be.                                                                      |
| Empty block    | `---\n---\n` is valid and yields an empty `meta()`. Check `kind()` to tell it apart from a document with no frontmatter.    |
| Body start     | Immediately after the closing fence line. Blank lines there belong to the body; nothing is trimmed.                         |
| Fences in body | Irrelevant. The first closing fence ends the block.                                                                         |

## Unterminated fences

A leading `---` is also a Markdown thematic break, so what an unclosed fence means is a policy decision, not a detail:

```rust
use headmatter::{Options, Unclosed, split_with};

// Default: an error carrying the byte offset of the fence.
assert!(headmatter::split("---\n\n# Title\n").is_err());

// For arbitrary Markdown: treat the whole document as body.
let options = Options { unclosed: Unclosed::AsBody, ..Options::default() };
let matter = split_with("---\n\n# Title\n", options).expect("lenient mode never fails");
assert_eq!(matter.kind(), None);
```

`Error::Unclosed { offset }` points at the fence itself, so the line number is
`doc[..offset].matches('\n').count() + 1`.

`Options::allow_leading_blank_lines` (default `false`) accepts blank lines before the opening fence. The default is
strict, like Jekyll and Hugo; otherwise every `---` further down could be mistaken for a fence.

## What this crate does not do

- **No TOML or JSON deserialization.** YAML is the only format with a parser built in; for `+++` blocks `meta()` stays
  raw text, and the `toml` crate is a `&str` away.
- **No JSON frontmatter.** It has no line delimiter, so finding its end needs a real brace scanner, and `{`-prefixed
  documents are vanishingly rare next to the line-fenced formats.
- **No writing.** `Matter` borrows from the input, so a round-trip is string formatting at the call site. This crate
  never has to decide how comments, quoting or line endings survive an edit.
- **No schema.** Validating `name`, `description` or `allowed-tools` belongs to the format that defines them.
- **No trimming.** `body()` is byte-identical to the input tail, so offsets stay exact and nothing is silently dropped.

## Alternatives

[`gray_matter`](https://crates.io/crates/gray_matter) is the mature, batteries-included option: one `Pod` type covers
YAML, TOML and JSON, with custom engines on top. `headmatter` stays narrower — line-fenced blocks only, raw text and
byte offsets always, YAML through `yaml_serde`, and nothing else.
