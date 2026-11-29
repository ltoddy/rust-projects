# headmatter

Zero-copy frontmatter splitting: separate a document's metadata block from its body without allocating, copying, or
assuming a metadata format.

The crate does one thing. It finds the fenced block at the top of a document and returns the two halves as slices of the
input, each with the byte offset where it starts in the original buffer. `meta()` is the raw text between the fences;
turning it into a struct is the caller's job, with whatever YAML or TOML library is already on hand.

```toml
[dependencies]
headmatter = "0.1"
```

Requires Rust 1.85+ (edition 2024). No dependencies, and no features to configure.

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
let options = Options { unclosed: Unclosed::AsBody,..Options::default () };
let matter = split_with("---\n\n# Title\n", options).expect("lenient mode never fails");
assert_eq!(matter.kind(), None);
```

`Error::Unclosed { offset }` points at the fence itself, so the line number is
`doc[..offset].matches('\n').count() + 1`.

`Options::allow_leading_blank_lines` (default `false`) accepts blank lines before the opening fence. The default is
strict, like Jekyll and Hugo; otherwise every `---` further down could be mistaken for a fence.

## What this crate does not do

- **No deserialization.** There is no YAML, TOML or JSON dependency. `meta()` is raw text, and its format is the
  caller's problem — which keeps the crate out of the `serde_yaml` succession question entirely.
- **No JSON frontmatter.** It has no line delimiter, so finding its end needs a real brace scanner, and `{`-prefixed
  documents are vanishingly rare next to the line-fenced formats.
- **No writing.** `Matter` borrows from the input, so a round-trip is string formatting at the call site. This crate
  never has to decide how comments, quoting or line endings survive an edit.
- **No schema.** Validating `name`, `description` or `allowed-tools` belongs to the format that defines them.
- **No trimming.** `body()` is byte-identical to the input tail, so offsets stay exact and nothing is silently dropped.

## Alternatives

[`gray_matter`](https://crates.io/crates/gray_matter) is the mature, batteries-included option: it deserializes YAML,
TOML and JSON into generic `Pod` values and supports custom engines, at the cost of pulling in a parser per format.
`headmatter` is for the case where the offsets, the untouched raw text and the empty dependency list matter more than
having the parse handed to you.
