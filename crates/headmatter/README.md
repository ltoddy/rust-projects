# headmatter

Zero-copy frontmatter splitting: separate a document's metadata block from its body without allocating, copying, or
assuming a metadata format.

The crate does one thing. It finds the fenced block at the top of a document and returns the two halves as slices of the
input, each with the byte offset where it starts in the original buffer. `meta()` is the raw text between the fences;
turning it into a struct is one call, `Matter::yaml()` or `Matter::toml()`, or your own parser if you prefer.

```toml
[dependencies]
headmatter = "0.3" # YAML by default
# Replace the line above with one of these to select other features:
# headmatter = { version = "0.3", features = ["toml"] } # YAML + TOML
# headmatter = { version = "0.3", features = ["tokio"] } # YAML + async file I/O
# headmatter = { version = "0.3", features = ["toml", "tokio"] } # everything
# headmatter = { version = "0.3", default-features = false, features = ["toml"] } # TOML only
# headmatter = { version = "0.3", default-features = false } # splitting only
```

Requires Rust 1.85+ (edition 2024). Splitting recognizes both fence formats regardless of features and has no
dependencies when all features are off. Only `yaml` is enabled by default:

| Feature | Adds                                         | Pulls in                |
|---------|----------------------------------------------|-------------------------|
| `yaml`  | `Matter::yaml()`, `Error::Yaml`              | `serde`, `yaml_serde`   |
| `toml`  | `Matter::toml()`, `Error::Toml`              | `serde`, `toml`         |
| `tokio` | `read()`, `write()`, `Document`, `Error::Io` | `serde`, `tokio` (`fs`) |

`parse()` is available with either format feature and picks a parser based on the fence. `tokio` alone exposes
`read()` and `write()` but enables neither format, so they report `Error::Unsupported` when they reach a parser or
serializer that isn't enabled. Combining `tokio` and `toml` also enables TOML serialization and `Error::TomlSer`.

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
their offset, so a byte position inside `meta()` (on a UTF-8 character boundary) can be reported as a line in the
original file:

```rust
let key_offset = matter.meta().find("tools").expect("tools key is present");
let line = doc[..matter.meta_offset() + key_offset].matches('\n').count() + 1;
assert_eq!(line, 3);
```

## Parsing YAML and TOML

`parse` splits the document and deserializes the block in one call. To use the `Skill` type in these examples, add
Serde with derive support to your own `[dependencies]`:

```toml
serde = { version = "1", features = ["derive"] }
```

Parsing needs `Deserialize`; `Skill` also derives `Serialize` so it can be used with `write` below. This first example
uses the default `yaml` feature:

```rust
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Skill {
    name: String,
    description: String,
    #[serde(default, rename = "allowed-tools")]
    allowed_tools: Vec<String>,
}

fn main() -> Result<(), headmatter::Error> {
    let doc = "---\nname: demo\ndescription: Says hi.\nallowed-tools: [read, write]\n---\n# Title\n";
    let (skill, body) = headmatter::parse::<Skill>(doc)?;
    assert_eq!(skill.name, "demo");
    assert_eq!(body, "# Title\n");
    Ok(())
}
```

To get the offsets or the raw block as well, replace the `parse` call with these two steps:

```rust
let matter = headmatter::split(doc)?;
let skill: Skill = matter.yaml()?;
let body = matter.body();
```

With the `toml` feature on, use the same `Skill` type for TOML frontmatter (`+++`):

```rust
let doc = "+++\nname = \"demo\"\ndescription = \"Says hi.\"\nallowed-tools = [\"read\", \"write\"]\n+++\n# Title\n";

let matter = headmatter::split(doc)?;
assert_eq!(matter.kind(), Some(headmatter::Kind::Toml));

let skill: Skill = matter.toml()?;
assert_eq!(skill.description, "Says hi.");
```

`parse::<Skill>(doc)` works for either example: it picks YAML for `---` and TOML for `+++`. If the fence's parser is
not compiled in, `parse` returns `Error::Unsupported` rather than trying the other parser.

The block is handed to the parser untouched, so block scalars, anchors, comments, quoting and multi-line strings
behave exactly as they do in any other YAML or TOML file. `Matter::yaml()` and `Matter::toml()` report the parser's own
error type, while `parse` wraps it in this crate's `Error::Yaml` or `Error::Toml` next to `Error::Unclosed`, so both
failure modes share one type. Neither method checks the fence, so a `+++` block can still be read as YAML if you ask
for it; `kind()` is there to make that choice explicit.

Without frontmatter, `split` returns `kind() == None`, empty metadata, and the whole input as the body at byte offset
zero, including any BOM. `parse` (and `read` with `tokio` enabled) routes that empty metadata to the YAML branch.
With `yaml` enabled, the empty block is read as `null`, so deserializing into `Skill` returns `Error::Yaml`.
With `toml` but not `yaml`, the result is `Error::Unsupported(Kind::Yaml)`, not an empty TOML table.

Calling `Matter::toml()` directly on empty metadata does pass an empty table to the deserializer. That can work for
compatible types, but not for `Skill`, which has required fields. If a missing block is normal, check `kind()` first.
This example requires both format features:

```rust
let doc = "# Title\n";
let matter = headmatter::split(doc)?;
let skill: Option<Skill> = match matter.kind() {
    Some(headmatter::Kind::Yaml) => Some(matter.yaml()?),
    Some(headmatter::Kind::Toml) => Some(matter.toml()?),
    None => None,
};
assert!(skill.is_none());
```

## Reading and writing files

With the `tokio` feature, `read` and `write` use `tokio::fs` and must run on a Tokio runtime. To try the example
below, enable `headmatter`'s `tokio` feature, keep the default `yaml` feature, and add a direct Tokio dependency for
`#[tokio::main]`:

```toml
tokio = { version = "1", features = ["macros", "rt"] }
```

`read` returns a `Document<T>` with the source path, the deserialized metadata, and the body owned as a `String`.
`write` takes a serializable value and an explicit format, because a fresh document has no fence to infer it from.
Keep the `Skill` definition above and replace the synchronous `main` with this one. It creates or replaces
`SKILL.demo.md` and reads it back:

```rust
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), headmatter::Error> {
    let skill = Skill {
        name: "demo".into(),
        description: "Says hi.".into(),
        allowed_tools: vec!["read".into(), "write".into()],
    };
    let path = "SKILL.demo.md";
    headmatter::write(path, headmatter::Kind::Yaml, &skill, "# Title\n").await?;
    let doc = headmatter::read::<Skill>(path).await?;

    println!("{}: {}", doc.path().display(), doc.value().name);
    println!("{}", doc.body());

    let (path, skill, body) = doc.into_parts();
    assert_eq!(path, std::path::Path::new("SKILL.demo.md"));
    assert_eq!(skill.description, "Says hi.");
    assert_eq!(body, "# Title\n");
    Ok(())
}
```

The path is kept so a caller that collects documents and processes them later still knows each one's origin, and so
relative links in the body can be resolved against the file's directory. `read` takes `impl Into<PathBuf>`, so an owned
path is moved in rather than copied. Errors carry no path, because only the caller knows how its own error type should
be attributed — wrap them where the path is at hand:

```rust
async fn read_skills(paths: impl IntoIterator<Item = std::path::PathBuf>) {
    for path in paths {
        match headmatter::read::<Skill>(&path).await {
            Ok(doc) => println!("{}: {}", doc.path().display(), doc.value().name),
            Err(err) => eprintln!("{}: {err}", path.display()),
        }
    }
}
```

`write` composes the block from scratch — fence, serialized value, fence, then the body verbatim — so comments,
quoting and key order from a file that was read earlier do not survive. To write TOML instead, enable `toml` and pass
`Kind::Toml`.

`read` and `write` report a format whose feature is off as `Error::Unsupported`, and file-system failures as
`Error::Io`. Serialization failures are `Error::Yaml` or `Error::TomlSer`.

## What counts as frontmatter

| Rule           | Behaviour                                                                                                                                |
|----------------|------------------------------------------------------------------------------------------------------------------------------------------|
| Opening fence  | `---` (YAML) or `+++` (TOML) on the first line by default. A leading UTF-8 BOM is skipped when looking for it.                           |
| Leading lines  | With `Options::allow_leading_blank_lines` set, `split_with` skips empty lines before the opener. Space- or tab-only lines are not empty. |
| Closing fence  | `---` or `...` for YAML, `+++` for TOML. Fences do not mix: a `+++` opener is not closed by `---`.                                       |
| Fence text     | The whole line must match, without indentation or trailing spaces. `--- ` is not a fence.                                                |
| Line endings   | `\n` and `\r\n` can be mixed. A final `\r` at EOF is also ignored when matching a fence.                                                 |
| End of input   | A closing fence at EOF needs no final newline and leaves an empty body. A lone opening fence at EOF is unclosed.                         |
| Empty block    | `---\n---\n` yields an empty `meta()`. Check `kind()` to tell it apart from a document with no frontmatter.                              |
| Body start     | Immediately after the closing fence line. Blank lines there belong to the body; nothing is trimmed.                                      |
| Fences in body | Irrelevant. The first matching closing fence ends the block.                                                                             |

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
