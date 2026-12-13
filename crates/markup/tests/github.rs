//! Structural snapshots of the block tree produced by the GitHub parser.

mod common;

use common::outline;
use markup::github;

fn snapshot(markdown: &str) -> String {
    outline(&github::parse(markdown))
}

#[test]
fn headings() {
    insta::assert_snapshot!(snapshot(
        "# One\n## Two\n### Three\n#### Four\n##### Five\n###### Six\n\nSetext\n===\n"
    ));
}

#[test]
fn inline_styles() {
    insta::assert_snapshot!(snapshot(
        "plain **bold** *italic* ***both*** ~~gone~~ `code` **bold `code` inside**\n"
    ));
}

#[test]
fn line_breaks() {
    insta::assert_snapshot!(snapshot(
        "soft\nbreak\n\nhard  \nbreak\n\nbackslash\\\nbreak\n"
    ));
}

#[test]
fn file_line_breaks() {
    assert_eq!(
        github::parse_file("soft\nbreak\n\n- wrapped\n  item\n"),
        github::parse("soft break\n\n- wrapped item\n")
    );
    let hard = "hard  \nbreak\n\nbackslash\\\nbreak\n";
    assert_eq!(github::parse_file(hard), github::parse(hard));
    assert_eq!(
        github::parse_file_mapped("soft\nbreak\n").0,
        github::parse_file("soft\nbreak\n")
    );
}

#[test]
fn links() {
    insta::assert_snapshot!(snapshot(
        "[**bold** label](https://a.example) and [ref][r] and <https://b.example>\n\n\
         [r]: https://ref.example\n"
    ));
}

#[test]
fn autolinks() {
    insta::assert_snapshot!(snapshot(
        "see https://example.com/path. or www.example.com, mail a@example.com\n"
    ));
}

#[test]
fn preview_images_keep_comment_mapping_and_rich_copy_links() {
    let source = "one\ntwo [![**CI**](https://img.example/a.png)](https://ci.example) ![ ](docs/shot%201.png) end";
    let (preview, map) = github::parse_preview_mapped(source);
    assert_eq!(preview, github::parse_preview(source));
    let (copy, copy_map) = github::parse_mapped(source);
    assert_eq!(map, copy_map);
    let markup::Block::Paragraph(spans) = &preview.blocks[0] else {
        panic!()
    };
    assert_eq!(
        spans.iter().map(|s| s.text.as_str()).collect::<String>(),
        "one\ntwo CI shot 1.png end"
    );
    let images: Vec<_> = spans.iter().filter(|s| s.image.is_some()).collect();
    assert_eq!(images.len(), 2);
    assert_eq!(
        images[0].image.as_ref().unwrap().src,
        "https://img.example/a.png"
    );
    assert_eq!(images[0].link.as_deref(), Some("https://ci.example"));
    assert_eq!(images[1].image.as_ref().unwrap().src, "docs/shot%201.png");
    assert_eq!(
        markup::rich_text::pasted_mapped(&preview, &map),
        (preview.clone(), map)
    );
    assert_eq!(markup::rich_text::pasted(&preview), preview);
    let html = markup::rich_text::html(&copy);
    assert!(!html.contains("<img"));
    assert!(html.contains("href=\"https://ci.example\""));
    assert!(html.contains("shot 1.png"));
}

#[test]
fn preview_only_loads_markdown_images() {
    let source = "one\ntwo <img src=\"https://example.org/a.png\"> [link](https://example.org/b.png) `![](c.png)`";
    assert_eq!(
        github::parse_preview_mapped(source),
        github::parse_mapped(source)
    );
    let (preview, map) = github::parse_preview_mapped("![](logo.png) next");
    assert_eq!(map, github::parse_mapped("![](logo.png) next").1);
    let markup::Block::Paragraph(spans) = &preview.blocks[0] else {
        panic!()
    };
    assert_eq!(spans[0].text, "logo.png");
    assert!(spans[0].image.is_some());
}

#[test]
fn images() {
    insta::assert_snapshot!(snapshot(
        "![alt text](https://img.example/a.png)\n\n\
         [![CI](https://img.example/badge.svg)](https://ci.example)\n"
    ));
}

#[test]
fn entities_and_unicode() {
    insta::assert_snapshot!(snapshot("&amp; &copy; \\*not em\\* 日本語 — ünïcode\n"));
}

#[test]
fn bullet_and_ordered_lists() {
    insta::assert_snapshot!(snapshot(
        "- one\n- two\n  - nested\n    1. deep\n\n3. three\n4. four\n"
    ));
}

#[test]
fn loose_list() {
    insta::assert_snapshot!(snapshot(
        "- first\n\n  second paragraph\n\n- item\n\n  ```\n  code in item\n  ```\n"
    ));
}

#[test]
fn task_lists() {
    insta::assert_snapshot!(snapshot(
        "- [x] done\n- [ ] todo\n- plain\n  - [X] nested done\n\n> - [ ] in quote\n"
    ));
}

/// The text after toggling the task item at `path`, if it is one.
fn toggled(markdown: &str, path: &[usize]) -> Option<String> {
    let (range, with) = github::toggle_task(markdown, path)?;
    let mut out = markdown.to_owned();
    out.replace_range(range, with);
    Some(out)
}

#[test]
fn toggling_a_task_edits_only_its_own_checkbox() {
    let source = "- [ ] same\n- [ ] same\n- [x] same\n";
    assert_eq!(
        toggled(source, &[0, 1]).as_deref(),
        Some("- [ ] same\n- [x] same\n- [x] same\n")
    );
    assert_eq!(
        toggled(source, &[0, 2]).as_deref(),
        Some("- [ ] same\n- [ ] same\n- [ ] same\n")
    );
}

#[test]
fn toggling_reaches_nested_quoted_and_uppercase_tasks() {
    let source = "Intro\n\n- plain\n  - [X] nested\n\n> 1. [ ] quoted\n";
    assert_eq!(
        toggled(source, &[1, 0, 1, 0]).as_deref(),
        Some("Intro\n\n- plain\n  - [ ] nested\n\n> 1. [ ] quoted\n")
    );
    assert_eq!(
        toggled(source, &[2, 0, 0]).as_deref(),
        Some("Intro\n\n- plain\n  - [X] nested\n\n> 1. [x] quoted\n")
    );
}

#[test]
fn toggling_finds_checkboxes_after_tabs_and_crlf() {
    assert_eq!(
        toggled("-\t[ ] tab\r\n-\t[x] tab\r\n", &[0, 1]).as_deref(),
        Some("-\t[ ] tab\r\n-\t[ ] tab\r\n")
    );
    assert_eq!(
        toggled("* é [ ]\n* [ ] émoji 🎉\n", &[0, 1]).as_deref(),
        Some("* é [ ]\n* [x] émoji 🎉\n")
    );
}

#[test]
fn only_task_items_toggle() {
    let source = "- plain\n- [ ] task\n\n```\n- [ ] code\n```\n\n[ ] text\n";
    assert_eq!(toggled(source, &[0, 0]), None);
    assert_eq!(toggled(source, &[0, 1, 0]), None);
    assert_eq!(toggled(source, &[1]), None);
    assert_eq!(toggled(source, &[2]), None);
    assert_eq!(toggled(source, &[9]), None);
    assert!(toggled(source, &[0, 1]).is_some());
}

#[test]
fn quotes() {
    insta::assert_snapshot!(snapshot("> quoted\nlazy continuation\n>\n> > nested\n"));
}

#[test]
fn alerts() {
    insta::assert_snapshot!(snapshot(
        "> [!NOTE]\n> Note body\n\n\
         > [!TIP]\n> Tip body\n\n\
         > [!IMPORTANT]\n> Important body\n\n\
         > [!WARNING]\n> Warning body\n\n\
         > [!CAUTION]\n> Caution **body**\n> - list in alert\n"
    ));
}

#[test]
fn non_alert_markers_stay_quotes() {
    insta::assert_snapshot!(snapshot(
        "> [!FOO]\n> unknown kind\n\n> [!NOTE] Custom title\n> body\n"
    ));
}

#[test]
fn code_blocks() {
    insta::assert_snapshot!(snapshot(
        "```rust title=x\nfn main() {\n    println!(\"hi\");\n}\n```\n\n\
         ```\nno lang\n\n```\n\n    indented code\n\n```\nunclosed fence\n"
    ));
}

#[test]
fn tables() {
    insta::assert_snapshot!(snapshot(
        "| Left | Center | Right | None |\n|:-----|:------:|------:|------|\n\
         | `a\\|b` | **c** | 3 | |\n| ragged |\n"
    ));
}

#[test]
fn rule_and_html() {
    insta::assert_snapshot!(snapshot(
        "above\n\n---\n\n<details>\n<summary>More</summary>\n</details>\n\n\
         <!-- template comment -->\n\ninline <b>tag</b> and <!-- hidden --> comment\n"
    ));
}

#[test]
fn empty_document() {
    insta::assert_snapshot!(snapshot(""));
}

/// The outline of a repository file, as GitHub renders it.
fn file_snapshot(markdown: &str) -> String {
    outline(&github::parse_file(markdown))
}

#[test]
fn file_readme_html() {
    let readme = include_str!("fixtures/github_file/readme_html.md");
    insta::assert_snapshot!(file_snapshot(readme));
}

#[test]
fn file_html_blocks_hold_markdown_between_blank_lines() {
    insta::assert_snapshot!(file_snapshot(
        "<div align=\"right\">\n\n**bold** and [link](https://a.example)\n\n</div>\n\n\
         <div>\n**not markdown** here\n</div>\n"
    ));
}

#[test]
fn file_inline_html_styles_markdown_text() {
    insta::assert_snapshot!(file_snapshot(
        "Press <kbd>Ctrl</kbd>+<kbd>C</kbd>, <ins>underlined *and em*</ins>, \
         <b>bold</b><br>next line, <a href=\"https://a.example\">a <i>link</i></a> \
         and <img src=\"i.png\" alt=\"inline\" width=\"20\" align=\"middle\">.\n"
    ));
}

#[test]
fn image_valign_aligns_it_like_align() {
    let align = |markdown: &str| {
        let doc = github::parse_file(markdown);
        format!("{doc:?}")
            .split("align: ")
            .nth(1)
            .map(|rest| rest.split([',', ' ']).next().unwrap_or_default().to_owned())
    };
    let middle = Some("Middle".to_owned());
    assert_eq!(
        align("<p><img src=\"i.png\" valign=\"middle\"> x</p>\n"),
        middle
    );
    assert_eq!(
        align("<p><img src=\"i.png\" align=\"middle\" valign=\"top\"> x</p>\n"),
        middle
    );
    assert_eq!(
        align("<p><img src=\"i.png\"> x</p>\n"),
        Some("Baseline".to_owned())
    );
}

#[test]
fn file_html_whitespace_collapses() {
    insta::assert_snapshot!(file_snapshot(
        "<p>\n  one\n    two&nbsp;&nbsp;three <em> four </em>\n  five<br/>\n  six<br>\n</p>\n"
    ));
}

#[test]
fn file_html_lists_pre_rules_and_quotes() {
    insta::assert_snapshot!(file_snapshot(
        "<ol start=\"3\">\n<li>three\n<li>four</li>\n</ol>\n\n\
         <pre>\n  keep   this &lt;b&gt;\n</pre>\n\n<hr>\n\n<blockquote>quoted</blockquote>\n"
    ));
}

#[test]
fn file_html_tables() {
    insta::assert_snapshot!(file_snapshot(
        "<table>\n<thead><tr><th>Name</th><th align=\"right\">Size</th></tr></thead>\n\
         <tbody>\n<tr valign=\"top\"><td colspan=\"2\">wide</td></tr>\n\
         <tr><td>a<td>b\n</tbody>\n</table>\n"
    ));
}

#[test]
fn file_picture_sources_pick_the_color_scheme() {
    insta::assert_snapshot!(file_snapshot(
        "<picture>\n  <source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png\">\n  \
         <source media=\"(prefers-color-scheme: light)\" srcset=\"light.png 1x, light@2x.png 2x\">\n  \
         <img alt=\"Logo\" src=\"fallback.png\" height=\"40\">\n</picture>\n"
    ));
}

#[test]
fn file_details_show_only_the_summary_until_open() {
    insta::assert_snapshot!(file_snapshot(
        "<details>\n<summary>Closed</summary>\n\nhidden\n\n</details>\n\n\
         <details open>\n<summary><b>Open</b></summary>\n\nshown\n\n</details>\n"
    ));
}

#[test]
fn file_html_drops_unsafe_markup() {
    insta::assert_snapshot!(file_snapshot(
        "<script>alert(1)</script>\n\n<style>p { color: red }</style>\n\n\
         <a href=\"javascript:alert(1)\">no link</a> <img src=\"data:image/png;base64,AA\" alt=\"no image\">\n\n\
         <center><font color=\"red\">kept text</font></center>\n"
    ));
}

#[test]
fn comments_keep_html_as_written() {
    let html = "<p align=\"center\">\n  <b>bold</b>\n</p>\n";
    assert_eq!(
        github::parse(html).blocks,
        [markup::Block::Html(html.trim_end().to_owned())]
    );
}

#[test]
fn image_without_alt_text_shows_its_file_name() {
    insta::assert_snapshot!(snapshot(
        "![](docs/shot%201.png?raw=true) and ![ ](https://x.io/a.png) and ![alt](b.png)\n"
    ));
}
