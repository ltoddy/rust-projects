//! Boundary behaviour of [`headmatter::split`], one document per case.

use headmatter::{Error, Kind, Options, Unclosed, split, split_with};

const DOC: &str = "---\nname: demo\ntools: [read, write]\n---\n# Title\n\nBody.\n";

#[test]
fn splits_yaml_frontmatter() {
    let matter = split(DOC).expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.meta(), "name: demo\ntools: [read, write]\n");
    assert_eq!(matter.body(), "# Title\n\nBody.\n");
    assert_eq!(matter.meta_offset(), 4);
    assert_eq!(matter.body_offset(), 40);
}

#[test]
fn splits_toml_frontmatter() {
    let doc = "+++\ntitle = \"demo\"\n+++\nbody\n";
    let matter = split(doc).expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Toml));
    assert_eq!(matter.meta(), "title = \"demo\"\n");
    assert_eq!(matter.body(), "body\n");
}

#[test]
fn document_without_frontmatter_is_all_body() {
    let doc = "# Title\n\nJust Markdown.\n";
    let matter = split(doc).expect("nothing to fail on");

    assert_eq!(matter.kind(), None);
    assert_eq!(matter.meta(), "");
    assert_eq!(matter.meta_offset(), 0);
    assert_eq!(matter.body(), doc);
    assert_eq!(matter.body_offset(), 0);
}

#[test]
fn empty_frontmatter_is_still_frontmatter() {
    let matter = split("---\n---\nbody").expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.meta(), "");
    assert_eq!(matter.body(), "body");
    assert_eq!(matter.body_offset(), 8);
}

#[test]
fn yaml_end_marker_closes_the_block() {
    let matter = split("---\na: 1\n...\nbody").expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.meta(), "a: 1\n");
    assert_eq!(matter.body(), "body");
}

#[test]
fn crlf_documents_are_split_at_the_right_bytes() {
    let doc = "---\r\na: 1\r\n---\r\nbody\r\n";
    let matter = split(doc).expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.meta(), "a: 1\r\n");
    assert_eq!(matter.body(), "body\r\n");
    assert_eq!(matter.body_offset(), 16);
}

#[test]
fn bom_before_the_fence_is_skipped() {
    let doc = "\u{feff}---\na: 1\n---\nbody";
    let matter = split(doc).expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.meta(), "a: 1\n");
    assert_eq!(matter.body(), "body");
    assert_eq!(matter.meta_offset(), 7);
}

#[test]
fn bom_only_document_is_all_body() {
    let doc = "\u{feff}# Title\n";
    let matter = split(doc).expect("nothing to fail on");

    assert_eq!(matter.kind(), None);
    assert_eq!(matter.body(), doc);
}

#[test]
fn unterminated_fence_is_an_error_by_default() {
    let doc = "---\n\n# Title\n";
    let err = split(doc).expect_err("no closing fence");

    assert!(matches!(err, Error::Unclosed { offset: 0 }));
    assert!(err.to_string().contains("never closed"));
}

#[test]
fn unterminated_fence_can_be_treated_as_body() {
    let doc = "---\n\n# Title\n";
    let options = Options { unclosed: Unclosed::AsBody, ..Options::default() };
    let matter = split_with(doc, options).expect("lenient mode never fails");

    assert_eq!(matter.kind(), None);
    assert_eq!(matter.body(), doc);
    assert_eq!(matter.body_offset(), 0);
}

#[test]
fn a_fence_alone_is_unterminated() {
    assert!(matches!(split("---"), Err(Error::Unclosed { offset: 0 })));
    assert!(matches!(split("---\n"), Err(Error::Unclosed { offset: 0 })));
}

#[test]
fn blank_lines_after_the_fence_belong_to_the_body() {
    let matter = split("---\na: 1\n---\n\n\nbody").expect("well-formed document");

    assert_eq!(matter.body(), "\n\nbody");
}

#[test]
fn fence_with_trailing_space_is_not_a_fence() {
    let doc = "--- \na: 1\n---\nbody";
    let matter = split(doc).expect("no fence is not an error");

    assert_eq!(matter.kind(), None);
    assert_eq!(matter.body(), doc);
}

#[test]
fn fences_must_match_their_format() {
    let toml_opened = "+++\na = 1\n---\nbody";
    assert!(matches!(split(toml_opened), Err(Error::Unclosed { offset: 0 })));

    let yaml_opened = "---\na: 1\n+++\nbody";
    assert!(matches!(split(yaml_opened), Err(Error::Unclosed { offset: 0 })));
}

#[test]
fn a_leading_blank_line_disqualifies_the_fence_by_default() {
    let doc = "\n---\na: 1\n---\nbody";
    let matter = split(doc).expect("no fence is not an error");

    assert_eq!(matter.kind(), None);
    assert_eq!(matter.body(), doc);
}

#[test]
fn leading_blank_lines_can_be_allowed() {
    let doc = "\n\n---\na: 1\n---\nbody";
    let options = Options { allow_leading_blank_lines: true, ..Options::default() };
    let matter = split_with(doc, options).expect("well-formed document");

    assert_eq!(matter.kind(), Some(Kind::Yaml));
    assert_eq!(matter.meta(), "a: 1\n");
    assert_eq!(matter.meta_offset(), 6);
    assert_eq!(matter.body(), "body");
}

#[test]
fn unclosed_error_points_at_the_fence_not_the_blank_lines() {
    let doc = "\n\n---\na: 1\n";
    let options = Options { allow_leading_blank_lines: true, ..Options::default() };

    assert!(matches!(split_with(doc, options), Err(Error::Unclosed { offset: 2 })));
}

#[test]
fn a_space_only_line_is_not_blank() {
    let doc = "   \n---\na: 1\n---\nbody";
    let options = Options { allow_leading_blank_lines: true, ..Options::default() };
    let matter = split_with(doc, options).expect("no fence is not an error");

    assert_eq!(matter.kind(), None);
}

#[test]
fn fences_inside_the_body_are_irrelevant() {
    let doc = "---\na: 1\n---\nbody\n\n---\n\nmore\n";
    let matter = split(doc).expect("well-formed document");

    assert_eq!(matter.meta(), "a: 1\n");
    assert_eq!(matter.body(), "body\n\n---\n\nmore\n");
}

#[test]
fn document_that_ends_at_the_closing_fence_has_an_empty_body() {
    let matter = split("---\na: 1\n---").expect("well-formed document");

    assert_eq!(matter.meta(), "a: 1\n");
    assert_eq!(matter.body(), "");
    assert_eq!(matter.body_offset(), 12);
}

#[test]
fn empty_document_has_no_frontmatter() {
    let matter = split("").expect("nothing to fail on");

    assert_eq!(matter.kind(), None);
    assert_eq!(matter.body(), "");
    assert_eq!(matter.body_offset(), 0);
}

#[test]
fn meta_and_body_are_slices_of_the_input() {
    let matter = split(DOC).expect("well-formed document");

    let start = DOC.as_ptr() as usize;
    let end = start + DOC.len();
    let within = |slice: &str| {
        let ptr = slice.as_ptr() as usize;
        ptr >= start && ptr + slice.len() <= end
    };

    assert!(within(matter.meta()));
    assert!(within(matter.body()));
    assert_eq!(matter.meta(), &DOC[matter.meta_offset()..][..matter.meta().len()]);
    assert_eq!(matter.body(), &DOC[matter.body_offset()..]);
}

#[test]
fn unicode_metadata_keeps_offsets_on_char_boundaries() {
    let doc = "---\n名称: 示例 🎯\n---\n正文\n";
    let matter = split(doc).expect("well-formed document");

    assert_eq!(matter.meta(), "名称: 示例 🎯\n");
    assert_eq!(matter.body(), "正文\n");
    assert_eq!(matter.body_offset(), "---\n名称: 示例 🎯\n---\n".len());
}
