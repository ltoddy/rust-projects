//! `Matter::toml` deserialization.

#![cfg(feature = "toml")]

use std::collections::HashMap;

use headmatter::{Error, Kind, parse, split};
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
struct Skill {
    name: String,
    description: String,
    #[serde(default, rename = "allowed-tools")]
    allowed_tools: Vec<String>,
}

#[test]
fn deserializes_skill_metadata() {
    let doc = "+++\nname = \"demo\"\ndescription = \"Says hi.\"\nallowed-tools = [\"read\", \"write\"]\n+++\n# Title\n";
    let matter = split(doc).expect("frontmatter is closed");
    let skill: Skill = matter.toml().expect("valid TOML");

    assert_eq!(skill.name, "demo");
    assert_eq!(skill.description, "Says hi.");
    assert_eq!(skill.allowed_tools, ["read", "write"]);
    assert_eq!(matter.kind(), Some(Kind::Toml));
    assert_eq!(matter.body(), "# Title\n");
}

#[test]
fn multi_line_strings_and_comments_are_read_verbatim() {
    let doc =
        "+++\n# a comment\nname = \"demo\"\ndescription = \"\"\"\nSays hi.\n\"\"\"\n+++\nbody\n";
    let matter = split(doc).expect("frontmatter is closed");
    let skill: Skill = matter.toml().expect("valid TOML");

    assert_eq!(skill.description, "Says hi.\n");
}

#[test]
fn nested_tables_are_reachable() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Metadata {
        owner: Owner,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Owner {
        name: String,
    }

    let doc = "+++\n[owner]\nname = \"demo\"\n+++\nbody\n";
    let matter = split(doc).expect("frontmatter is closed");
    let metadata: Metadata = matter.toml().expect("valid TOML");

    assert_eq!(metadata.owner, Owner { name: "demo".to_owned() });
}

#[test]
fn a_dynamic_table_needs_no_struct() {
    let matter = split("+++\nname = \"demo\"\n+++\nbody\n").expect("frontmatter is closed");
    let table: HashMap<String, String> = matter.toml().expect("valid TOML");

    assert_eq!(table.get("name").map(String::as_str), Some("demo"));
}

#[test]
fn malformed_toml_is_reported() {
    let matter = split("+++\nname = \n+++\nbody\n").expect("frontmatter is closed");

    assert!(matter.toml::<Skill>().is_err());
}

#[test]
fn a_missing_required_field_is_reported() {
    let matter = split("+++\nname = \"demo\"\n+++\nbody\n").expect("frontmatter is closed");

    assert!(matter.toml::<Skill>().is_err());
}

#[test]
fn an_empty_block_is_an_empty_table() {
    #[derive(Debug, Default, Deserialize, PartialEq)]
    #[serde(default)]
    struct AllOptional {
        name: Option<String>,
    }

    let matter = split("+++\n+++\nbody\n").expect("frontmatter is closed");
    let empty: AllOptional = matter.toml().expect("an empty block is a table");

    assert_eq!(empty, AllOptional { name: None });

    // A struct with a required field still fails, it just fails for a missing
    // key rather than for a null document.
    assert!(matter.toml::<Skill>().is_err());
}

#[cfg(feature = "yaml")]
#[test]
fn toml_frontmatter_is_not_yaml() {
    let matter = split("+++\ntitle = \"demo\"\n+++\nbody\n").expect("frontmatter is closed");

    assert_eq!(matter.kind(), Some(Kind::Toml));
    assert!(matter.yaml::<Skill>().is_err());
}

#[test]
fn the_toml_error_renders_inside_the_crate_error() {
    let err = parse::<Skill>("+++\nname = \n+++\nbody\n").expect_err("bad TOML");

    assert!(err.to_string().starts_with("invalid TOML frontmatter: "));
    assert!(matches!(err, Error::Toml(_)));
    assert!(std::error::Error::source(&err).is_some());
}

#[test]
fn parse_follows_the_fence() {
    let doc = "+++\nname = \"demo\"\ndescription = \"Says hi.\"\nallowed-tools = [\"read\"]\n+++\n# Title\n";
    let (skill, body) = parse::<Skill>(doc).expect("well-formed document");

    assert_eq!(skill.name, "demo");
    assert_eq!(skill.description, "Says hi.");
    assert_eq!(skill.allowed_tools, ["read"]);
    assert_eq!(body, "# Title\n");
}

#[test]
fn a_missing_toml_field_is_reported_as_toml() {
    let err = parse::<Skill>("+++\nother = 1\n+++\nbody\n").expect_err("name is required");

    assert!(matches!(err, Error::Toml(_)));
}

#[cfg(not(feature = "yaml"))]
#[test]
fn a_yaml_fence_without_the_yaml_feature_is_reported() {
    let err = parse::<Skill>("---\nname: demo\n---\nbody\n").expect_err("no YAML parser");

    assert!(matches!(err, Error::Unsupported(Kind::Yaml)));
    assert!(err.to_string().contains("`yaml` feature"));
}
