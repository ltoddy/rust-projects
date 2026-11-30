//! `read()` / `write()`, and what they do when a format feature is off.

#![cfg(feature = "tokio")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(any(feature = "yaml", feature = "toml"))]
use headmatter::write;
use headmatter::{Error, Kind, read};
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Skill {
    name: String,
    #[serde(default, rename = "allowed-tools")]
    allowed_tools: Vec<String>,
}

/// A path under the system temp directory, unique per test.
fn temp_file(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("headmatter-{}-{tag}-{n}.md", std::process::id()))
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn reads_yaml_frontmatter_and_body_from_a_file() {
    let path = temp_file("read-yaml");
    tokio::fs::write(&path, "---\nname: demo\nallowed-tools: [read]\n---\n# Title\n\nBody.\n")
        .await
        .expect("write fixture");

    let doc = read::<Skill>(&path).await.expect("read");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.path(), path);
    assert_eq!(doc.value().name, "demo");
    assert_eq!(doc.value().allowed_tools, ["read"]);
    assert_eq!(doc.body(), "# Title\n\nBody.\n");
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn into_parts_returns_the_source_path_first() {
    let path = temp_file("into-parts");
    tokio::fs::write(&path, "---\nname: demo\n---\nBody.\n").await.expect("write fixture");

    let doc = read::<Skill>(&path).await.expect("read");
    std::fs::remove_file(&path).expect("cleanup");

    let (source, skill, body) = doc.into_parts();
    assert_eq!(source, path);
    assert_eq!(skill.name, "demo");
    assert_eq!(body, "Body.\n");
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn a_pathbuf_can_be_moved_in_and_comes_back_out() {
    let path = temp_file("moved-path");
    tokio::fs::write(&path, "---\nname: demo\n---\nBody.\n").await.expect("write fixture");

    // No borrow: the owned path is handed over and handed back.
    let doc = read::<Skill>(path.clone()).await.expect("read");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.path(), path);
    assert_eq!(doc.into_parts().0, path);
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn documents_from_different_files_are_not_equal() {
    let first_path = temp_file("same-content-a");
    let second_path = temp_file("same-content-b");
    let text = "---\nname: demo\n---\nBody.\n";
    tokio::fs::write(&first_path, text).await.expect("write first fixture");
    tokio::fs::write(&second_path, text).await.expect("write second fixture");

    let first = read::<Skill>(&first_path).await.expect("read first");
    let second = read::<Skill>(&second_path).await.expect("read second");
    std::fs::remove_file(&first_path).expect("cleanup");
    std::fs::remove_file(&second_path).expect("cleanup");

    // Same metadata and body, different origin: a document is the origin too.
    assert_ne!(first, second);
    assert_eq!(first.body(), second.body());
}

#[cfg(feature = "toml")]
#[tokio::test]
async fn reads_toml_frontmatter_from_a_file() {
    let path = temp_file("read-toml");
    tokio::fs::write(&path, "+++\nname = \"demo\"\nallowed-tools = [\"read\"]\n+++\nBody.\n")
        .await
        .expect("write fixture");

    let doc = read::<Skill>(&path).await.expect("read");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.value().name, "demo");
    assert_eq!(doc.body(), "Body.\n");
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn writes_yaml_frontmatter_and_reads_it_back() {
    let path = temp_file("write-yaml");
    let skill = Skill { name: "demo".into(), allowed_tools: vec!["read".into(), "write".into()] };

    write(&path, Kind::Yaml, &skill, "# Title\n").await.expect("write");
    let text = tokio::fs::read_to_string(&path).await.expect("read fixture");

    assert!(text.starts_with("---\n"), "{text:?}");
    assert!(text.ends_with("---\n# Title\n"), "{text:?}");

    let doc = read::<Skill>(&path).await.expect("read back");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.value(), &skill);
    assert_eq!(doc.body(), "# Title\n");
}

#[cfg(feature = "toml")]
#[tokio::test]
async fn writes_toml_frontmatter_and_reads_it_back() {
    let path = temp_file("write-toml");
    let skill = Skill { name: "demo".into(), allowed_tools: vec!["read".into()] };

    write(&path, Kind::Toml, &skill, "Body.\n").await.expect("write");
    let text = tokio::fs::read_to_string(&path).await.expect("read fixture");

    assert!(text.starts_with("+++\nname = \"demo\"\n"), "{text:?}");
    assert!(text.ends_with("+++\nBody.\n"), "{text:?}");

    let doc = read::<Skill>(&path).await.expect("read back");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.value(), &skill);
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn a_missing_file_is_an_io_error() {
    let err = read::<Skill>(temp_file("missing")).await.expect_err("no such file");
    assert!(matches!(err, Error::Io(_)));
    assert!(err.to_string().starts_with("I/O error: "), "{err}");
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn a_file_without_frontmatter_fails_like_parse() {
    let path = temp_file("plain");
    tokio::fs::write(&path, "# Title\n").await.expect("write fixture");

    let err = read::<Skill>(&path).await.expect_err("no frontmatter");
    std::fs::remove_file(&path).expect("cleanup");

    assert!(matches!(err, Error::Yaml(_)));
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn an_unclosed_fence_is_reported_before_any_parsing() {
    let path = temp_file("unclosed");
    tokio::fs::write(&path, "---\nname: demo\n").await.expect("write fixture");

    let err = read::<Skill>(&path).await.expect_err("unclosed fence");
    std::fs::remove_file(&path).expect("cleanup");

    assert!(matches!(err, Error::Unclosed { .. }), "{err}");
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn an_empty_body_round_trips() {
    let path = temp_file("empty-body");
    let skill = Skill { name: "demo".into(), allowed_tools: Vec::new() };

    write(&path, Kind::Yaml, &skill, "").await.expect("write");
    let doc = read::<Skill>(&path).await.expect("read back");
    let text = tokio::fs::read_to_string(&path).await.expect("read fixture");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.body(), "");
    assert!(text.ends_with("---\n"), "{text:?}");
}

#[cfg(feature = "yaml")]
#[tokio::test]
async fn overwriting_a_file_replaces_it() {
    let path = temp_file("overwrite");
    let first = Skill { name: "first".into(), allowed_tools: Vec::new() };
    let second = Skill { name: "second".into(), allowed_tools: Vec::new() };

    write(&path, Kind::Yaml, &first, "one\n").await.expect("write first");
    write(&path, Kind::Yaml, &second, "two\n").await.expect("write second");

    let doc = read::<Skill>(&path).await.expect("read back");
    std::fs::remove_file(&path).expect("cleanup");

    assert_eq!(doc.value().name, "second");
    assert_eq!(doc.body(), "two\n");
}

#[cfg(all(feature = "yaml", not(feature = "toml")))]
#[tokio::test]
async fn writing_toml_without_the_toml_feature_is_reported() {
    let path = temp_file("no-toml");
    let skill = Skill { name: "demo".into(), allowed_tools: Vec::new() };

    let err = write(&path, Kind::Toml, &skill, "").await.expect_err("no TOML serializer");
    assert!(matches!(err, Error::Unsupported(Kind::Toml)), "{err}");
    assert!(!path.exists(), "nothing is written when composition fails");
}

#[cfg(all(feature = "toml", not(feature = "yaml")))]
#[tokio::test]
async fn writing_yaml_without_the_yaml_feature_is_reported() {
    let path = temp_file("no-yaml");
    let skill = Skill { name: "demo".into(), allowed_tools: Vec::new() };

    let err = write(&path, Kind::Yaml, &skill, "").await.expect_err("no YAML serializer");
    assert!(matches!(err, Error::Unsupported(Kind::Yaml)), "{err}");
    assert!(!path.exists(), "nothing is written when composition fails");
}

#[cfg(all(not(feature = "yaml"), not(feature = "toml")))]
#[tokio::test]
async fn reading_without_any_parser_feature_is_reported() {
    let path = temp_file("no-parser");
    tokio::fs::write(&path, "---\nname: demo\n---\nBody.\n").await.expect("write fixture");

    // The read itself works; there is just nothing to deserialize the block with.
    let err = read::<Skill>(&path).await.expect_err("no parser");
    std::fs::remove_file(&path).expect("cleanup");

    assert!(matches!(err, Error::Unsupported(Kind::Yaml)), "{err}");
}
