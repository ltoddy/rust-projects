//! `Matter::yaml` deserialization.

#![cfg(feature = "yaml")]

use std::collections::HashMap;

use headmatter::{Kind, split};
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
    let doc = "---\nname: demo\ndescription: Says hi.\nallowed-tools:\n  - read\n  - write\n---\n# Title\n";
    let matter = split(doc).expect("frontmatter is closed");
    let skill: Skill = matter.yaml().expect("valid YAML");

    assert_eq!(skill.name, "demo");
    assert_eq!(skill.description, "Says hi.");
    assert_eq!(skill.allowed_tools, ["read", "write"]);
    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.body(), "# Title\n");
}

#[test]
fn block_scalars_are_read_verbatim() {
    let doc = "---\nname: demo\ndescription: |\n  Line one.\n  Line two.\n---\nbody\n";
    let skill: Skill = split(doc).expect("frontmatter is closed").yaml().expect("valid YAML");

    assert_eq!(skill.description, "Line one.\nLine two.\n");
}

#[test]
fn scalars_keep_their_types() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Meta {
        version: u32,
        draft: bool,
        tags: Vec<String>,
        extra: Option<String>,
    }

    let doc = "---\nversion: 3\ndraft: true\ntags: [a, b]\n---\nbody\n";
    let meta: Meta = split(doc).expect("frontmatter is closed").yaml().expect("valid YAML");

    assert_eq!(
        meta,
        Meta { version: 3, draft: true, tags: vec!["a".into(), "b".into()], extra: None }
    );
}

#[test]
fn comments_inside_the_block_are_ignored() {
    let doc = "---\n# a note\nname: demo\n---\nbody\n";
    let map: HashMap<String, String> =
        split(doc).expect("frontmatter is closed").yaml().expect("valid YAML");

    assert_eq!(map.len(), 1);
    assert_eq!(map.get("name").map(String::as_str), Some("demo"));
}

#[test]
fn unicode_values_survive() {
    let doc = "---\nname: 示例\ndescription: 说你好 🎯\n---\n正文\n";
    let skill: Skill = split(doc).expect("frontmatter is closed").yaml().expect("valid YAML");

    assert_eq!(skill.name, "示例");
    assert_eq!(skill.description, "说你好 🎯");
}

#[test]
fn a_document_without_frontmatter_is_null_not_a_mapping() {
    let matter = split("# Title\n").expect("nothing to fail on");

    assert_eq!(matter.kind(), None);
    assert!(matter.yaml::<Skill>().is_err());
}

#[test]
fn an_empty_block_is_null_as_well() {
    let matter = split("---\n---\nbody").expect("frontmatter is closed");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert!(matter.yaml::<Skill>().is_err());
}

#[test]
fn malformed_yaml_is_reported() {
    let matter = split("---\nname: [unclosed\n---\nbody\n").expect("frontmatter is closed");

    assert!(matter.yaml::<Skill>().is_err());
}

#[test]
fn toml_frontmatter_is_not_yaml() {
    let matter = split("+++\ntitle = \"demo\"\n+++\nbody\n").expect("frontmatter is closed");

    assert_eq!(matter.kind(), Some(Kind::Toml));
    // `title = "demo"` is a plain YAML scalar, not a mapping a struct can take.
    assert!(matter.yaml::<Skill>().is_err());
}
