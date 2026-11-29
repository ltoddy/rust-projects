//! One-step `parse` of metadata and body.

#![cfg(feature = "yaml")]

use headmatter::{Error, parse};
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
struct Skill {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default, rename = "allowed-tools")]
    allowed_tools: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Strict {
    name: String,
}

#[test]
fn parses_metadata_and_body_in_one_call() {
    let doc =
        "---\nname: demo\ndescription: Says hi.\nallowed-tools: [read]\n---\n# Title\n\nBody.\n";
    let (skill, body) = parse::<Skill>(doc).expect("well-formed document");

    assert_eq!(skill.name, "demo");
    assert_eq!(skill.description, "Says hi.");
    assert_eq!(skill.allowed_tools, ["read"]);
    assert_eq!(body, "# Title\n\nBody.\n");
}

#[test]
fn the_body_is_still_a_slice_of_the_input() {
    let doc = "---\nname: demo\n---\nbody\n";
    let (_, body) = parse::<Skill>(doc).expect("well-formed document");

    let start = doc.as_ptr() as usize;
    let body_start = body.as_ptr() as usize;

    assert!(body_start >= start && body_start < start + doc.len());
    assert_eq!(body, &doc[body_start - start..]);
}

#[test]
fn an_unterminated_fence_is_reported() {
    let err = parse::<Skill>("---\nname: demo\n").expect_err("no closing fence");

    assert!(matches!(err, Error::Unclosed { offset: 0 }));
}

#[test]
fn invalid_yaml_is_reported() {
    let err = parse::<Skill>("---\nname: [unclosed\n---\nbody\n").expect_err("bad YAML");

    assert!(matches!(err, Error::Yaml(_)));
    assert!(std::error::Error::source(&err).is_some());
}

#[test]
fn a_document_without_frontmatter_is_reported_as_yaml() {
    let err = parse::<Skill>("# Title\n").expect_err("an empty block is null");

    assert!(matches!(err, Error::Yaml(_)));
}

#[test]
fn a_missing_required_field_is_reported_as_yaml() {
    let err = parse::<Strict>("---\nother: 1\n---\nbody\n").expect_err("name is required");

    assert!(matches!(err, Error::Yaml(_)));

    let (strict, _) = parse::<Strict>("---\nname: demo\n---\nbody\n").expect("name is present");

    assert_eq!(strict.name, "demo");
}

#[test]
fn the_yaml_error_renders_inside_the_crate_error() {
    let err = parse::<Skill>("---\nname: [unclosed\n---\nbody\n").expect_err("bad YAML");

    assert!(err.to_string().starts_with("invalid YAML frontmatter: "));
}
