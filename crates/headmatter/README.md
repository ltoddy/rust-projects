# headmatter

Zero-copy frontmatter splitting: separate a document's metadata block from its body without allocating, copying, or
assuming a metadata format.

The crate does one thing. It finds the fenced block at the top of a document and returns the two halves as slices of the
input, each with the byte offset where it starts in the original buffer. `meta()` is the raw text between the fences;
turning it into a struct is one call, `Matter::yaml()` or `Matter::toml()`, or your own parser if you prefer.

```toml
[dependencies]
headmatter = "0.3"                                        # `yaml`
headmatter = { version = "0.3", features = ["toml"] }                    # `yaml` + `toml`
headmatter = { version = "0.3", features = ["tokio"] }                   # `yaml` + file I/O
headmatter = { version = "0.3", features = ["toml", "tokio"] }          # everything
headmatter = { version = "0.3", default-features = false }              # splitting only
```

Requires Rust 1.85+ (edition 2024). Splitting pulls in nothing at all; everything else is opt-in:

| Feature | Adds                                         | Pulls in     |
|---------|----------------------------------------------|--------------|
| `yaml`  | `Matter::yaml()`, `Error::Yaml`              | `yaml_serde` |
| `toml`  | `Matter::toml()`, `Error::Toml`              | `toml`       |
| `tokio` | `read()`, `write()`, `Document`, `Error::Io` | `tokio`      |

`yaml` is the default, since that is what frontmatter usually is. `parse()` needs at least one parser and follows the
fence; `tokio` wraps the same split and parsers in `tokio::fs` and needs a format feature for anything to deserialize
with. With no features at all, the crate is `split()`, `Options` and byte offsets only.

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

## Parsing YAML and TOML

YAML is what frontmatter usually is, so `parse` splits the document and deserializes the block in one call, picking the
parser from the fence it found:

```rust
use serde::Deserialize;

#[derive(Deserialize)]
struct Skill {
    name: String,
    description: String,
    #[serde(default, rename = "allowed-tools")]
    allowed_tools: Vec<String>,
}

let doc = std::fs::read_to_string("SKILL.md") ?;
let (skill, body) = headmatter::parse::<Skill>( & doc) ?;
```

When the offsets or the untouched block are needed as well, do the two steps yourself:

```rust
let matter = headmatter::split( & doc) ?;
let skill: Skill = matter.yaml() ?;   // the fenced block, as YAML
let body = matter.body();            // the Markdown that follows
```

TOML frontmatter (`+++`) works the same way through `Matter::toml()`, once the `toml` feature is on:

```rust
let doc = "+++\nname = \"demo\"\nallowed-tools = [\"read\", \"write\"]\n+++\n# Title\n";

let matter = headmatter::split(doc) ?;
assert_eq!(matter.kind(), Some(headmatter::Kind::Toml));

let skill: Skill = matter.toml() ?;
```

`parse` handles both formats without the caller branching on `kind()`, and reports a fence whose parser is not
compiled in as `Error::Unsupported` rather than handing it to the other parser:

```rust
let (skill, body) = headmatter::parse::<Skill>( & doc) ?;   // `---` → YAML, `+++` → TOML
```

The block is handed to the parser untouched, so block scalars, anchors, comments, quoting and multi-line strings
behave exactly as they do in any other YAML or TOML file. `Matter::yaml()` and `Matter::toml()` report the parser's own
error type, while `parse` wraps it in this crate's `Error::Yaml` or `Error::Toml` next to `Error::Unclosed`, so both
failure modes share one type. Neither method checks the fence, so a `+++` block can still be read as YAML if you ask
for it; `kind()` is there to make that choice explicit.

One asymmetry worth knowing: a document with no frontmatter has an empty block, which YAML reads as `null` and TOML
reads as a table with no keys. Deserializing an empty block straight into a struct with required fields fails in both
cases, but for different reasons. Check `kind()` first when a missing block is a normal case:

```rust
let matter = headmatter::split( & doc) ?;
let skill: Option<Skill> = match matter.kind() {
Some(headmatter::Kind::Yaml) => Some(matter.yaml() ? ),
Some(headmatter::Kind::Toml) => Some(matter.toml() ? ),
None => None,
};
```

## Reading and writing files

With the `tokio` feature, `read` and `write` wrap the split and the parsers in `tokio::fs`. `read` returns a
`Document<T>`: where it came from, the deserialized metadata, and the body owned as a `String`, since the file's
contents are dropped once the block has been parsed.

```rust
let doc = headmatter::read::<Skill>("SKILL.md").await?;

println!("{}: {}", doc.path().display(), doc.value().name);
println!("{}", doc.body());

// (path, value, body)
let (path, skill, body) = doc.into_parts();
```

The path is kept so a caller that collects documents and processes them later still knows each one's origin, and so
relative links in the body can be resolved against the file's directory. `read` takes `impl Into<PathBuf>`, so an owned
path is moved in rather than copied. Errors carry no path, because only the caller knows how its own error type should
be attributed — wrap them where the path is at hand:

```rust
for path in paths {
    match headmatter::read::< Skill > ( &path).await {
        Ok(doc) => println ! ("{}: {}", doc.path().display(), doc.value().name),
        Err(err) => eprintln ! ("{}: {err}", path.display()),
    }
}
```

`write` goes the other way and takes the format explicitly, because a fresh document has no fence to infer it from:

```rust
headmatter::write("SKILL.md", headmatter::Kind::Yaml, & skill, "# Title\n").await?;
```

It composes the block from scratch — fence, serialized value, fence, then the body verbatim — so it writes documents
built in memory rather than rewriting existing ones: comments, quoting and key order of a file that was read earlier do
not survive. Formatting has to be lost somewhere, and doing it here keeps `Matter` a pair of borrowed slices.

A format whose feature is off is reported as `Error::Unsupported`, and file-system failures as `Error::Io`, so a single
`Error` covers splitting, parsing and I/O.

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

- **No JSON deserialization.** JSON has no line delimiter, so a `{`-prefixed block would need a real brace scanner; YAML
  (`yaml_serde`) and TOML (`toml`) are the two formats with a parser built in.
- **No comment-preserving edits.** `write` composes a fresh block out of a serialized value, so comments, quoting and
  key order of a file that was read earlier do not survive. `Matter` borrows from the input, and a caller that needs
  fidelity edits text it already has.
- **No schema.** Validating `name`, `description` or `allowed-tools` belongs to the format that defines them.
- **No trimming.** `body()` is byte-identical to the input tail, so offsets stay exact and nothing is silently dropped.

## Alternatives

[`gray_matter`](https://crates.io/crates/gray_matter) is the mature, batteries-included option: one `Pod` type covers
YAML, TOML and JSON, with custom engines on top. `headmatter` stays narrower — line-fenced blocks only, raw text and
byte offsets always, YAML through `yaml_serde`, TOML through `toml`, and nothing else.
