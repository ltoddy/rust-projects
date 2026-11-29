//! `yaml` on, `toml` off: splitting still handles both fences, but only the
//! enabled format can be deserialized.
//!
//! Run with `cargo test --no-default-features --features yaml`.

#![cfg(all(feature = "yaml", not(feature = "toml")))]

use headmatter::{Error, Kind, split};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Skill {
    name: String,
}

#[test]
fn a_toml_fence_is_still_split() {
    let matter = split("+++\nname = \"demo\"\n+++\nbody\n").expect("frontmatter is closed");

    assert_eq!(matter.kind(), Some(Kind::Toml));
    assert_eq!(matter.meta(), "name = \"demo\"\n");
    assert_eq!(matter.body(), "body\n");
}

#[test]
fn a_toml_fence_is_reported_rather_than_read_as_yaml() {
    let err = headmatter::parse::<Skill>("+++\nname = \"demo\"\n+++\nbody\n")
        .expect_err("no TOML parser");

    assert!(matches!(err, Error::Unsupported(Kind::Toml)));
    assert!(err.to_string().contains("`toml` feature"));
    assert!(std::error::Error::source(&err).is_none());
}

#[test]
fn yaml_still_parses() {
    let (skill, body) =
        headmatter::parse::<Skill>("---\nname: demo\n---\nbody\n").expect("well-formed document");

    assert_eq!(skill.name, "demo");
    assert_eq!(body, "body\n");
}
