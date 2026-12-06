//! HTML in a repository file, rendered as GitHub renders it.
//!
//! GitHub turns the markdown into HTML, passes the HTML through its
//! sanitizer and lets the browser lay it out. Here the HTML blocks and the
//! markdown blocks between them build one element tree, as the browser
//! would parse their concatenation, and the tree converts to blocks:
//! elements GitHub keeps take their meaning, others leave only their
//! content, comments are hidden, and text collapses its whitespace. Inline
//! HTML inside a markdown paragraph styles the text that follows it until
//! its end tag.

use std::ops::Range;

use comrak::nodes::{AstNode, NodeValue};

use super::{Inline, Walk};
use crate::source_map::{Lex, Node, Piece, Pieces};
use crate::{
    Alignment, Block, Dimension, Grid, GridCell, Image, List, ListItem, Span, SpanStyle, VAlign,
    push_span,
};

/// A tag as written; names are lowercase, attribute values undecoded.
#[derive(Debug, PartialEq, Eq)]
struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
}

/// A part of an HTML fragment, by its byte range in the fragment.
#[derive(Debug, PartialEq, Eq)]
enum Token {
    Start(Tag, Range<usize>),
    End(String, Range<usize>),
    Text(Range<usize>),
}

/// Elements with no content or end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Elements whose content is raw text up to their end tag.
const RAW_TEXT: &[&str] = &[
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
];

/// Elements removed with their content.
const DROPPED: &[&str] = &[
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "template",
    "head",
    "select",
    "object",
];

/// Block elements GitHub's sanitizer keeps. Others keep only their
/// content, which flows inline.
const BLOCK: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "h7",
    "h8",
    "blockquote",
    "pre",
    "ul",
    "ol",
    "li",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "hr",
    "dl",
    "dt",
    "dd",
    "details",
    "summary",
    "figure",
    "figcaption",
];

/// Elements whose start tag ends an open `<p>`.
const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "ul",
];

/// Splits `html` into tags and text. Comments, declarations, processing
/// instructions and the content of raw text elements produce nothing; a
/// `<` that starts no tag is text.
fn tokenize(html: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut text = 0;
    let mut at = 0;
    while let Some(found) = html[at..].find('<') {
        let start = at + found;
        let Some((markup, end)) = markup_at(html, start) else {
            at = start + 1;
            continue;
        };
        if text < start {
            tokens.push(Token::Text(text..start));
        }
        at = end;
        match markup {
            Markup::Start(tag) => {
                let raw = RAW_TEXT
                    .contains(&tag.name.as_str())
                    .then(|| tag.name.clone());
                tokens.push(Token::Start(tag, start..end));
                if let Some(name) = raw {
                    let close = format!("</{name}");
                    at = find_ascii_ci(html, at, &close).unwrap_or(html.len());
                }
            }
            Markup::End(name) => tokens.push(Token::End(name, start..end)),
            Markup::Skip => {}
        }
        text = at;
    }
    if text < html.len() {
        tokens.push(Token::Text(text..html.len()));
    }
    tokens
}

enum Markup {
    Start(Tag),
    End(String),
    Skip,
}

/// Where `needle`, in ASCII lowercase, first occurs in `haystack` from
/// `from`, ignoring ASCII case.
fn find_ascii_ci(haystack: &str, from: usize, needle: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let needle = needle.as_bytes();
    (from..bytes.len().saturating_sub(needle.len() - 1))
        .find(|&ix| bytes[ix..ix + needle.len()].eq_ignore_ascii_case(needle))
}

/// The markup starting at the `<` at `at`, and where it ends.
fn markup_at(html: &str, at: usize) -> Option<(Markup, usize)> {
    let rest = &html[at..];
    let skip_to = |from: usize, end: &str| {
        let close = rest[from..]
            .find(end)
            .map_or(html.len(), |ix| at + from + ix + end.len());
        Some((Markup::Skip, close))
    };
    if rest.starts_with("<!--") {
        return skip_to(2, "-->");
    }
    if rest.starts_with("<![CDATA[") {
        return skip_to(9, "]]>");
    }
    if rest.starts_with("<!") {
        return skip_to(2, ">");
    }
    if rest.starts_with("<?") {
        return skip_to(2, "?>");
    }
    let bytes = rest.as_bytes();
    let closing = bytes.get(1) == Some(&b'/');
    let name_start = if closing { 2 } else { 1 };
    if !bytes.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let mut ix = name_start;
    while bytes
        .get(ix)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-')
    {
        ix += 1;
    }
    let name = rest[name_start..ix].to_ascii_lowercase();
    if closing {
        let end = rest[ix..].find('>')? + ix + 1;
        return Some((Markup::End(name), at + end));
    }
    let mut attrs = Vec::new();
    loop {
        while bytes.get(ix).is_some_and(u8::is_ascii_whitespace) {
            ix += 1;
        }
        match bytes.get(ix)? {
            b'>' => return Some((Markup::Start(Tag { name, attrs }), at + ix + 1)),
            b'/' => {
                ix += 1;
                continue;
            }
            _ => {}
        }
        let attr_start = ix;
        while bytes
            .get(ix)
            .is_some_and(|c| !c.is_ascii_whitespace() && !b"\"'>/=".contains(c))
        {
            ix += 1;
        }
        if ix == attr_start {
            // A stray quote or `=`.
            ix += 1;
            continue;
        }
        let attr = rest[attr_start..ix].to_ascii_lowercase();
        let mut value_at = ix;
        while bytes.get(value_at).is_some_and(u8::is_ascii_whitespace) {
            value_at += 1;
        }
        let mut value = String::new();
        if bytes.get(value_at) == Some(&b'=') {
            ix = value_at + 1;
            while bytes.get(ix).is_some_and(u8::is_ascii_whitespace) {
                ix += 1;
            }
            match bytes.get(ix)? {
                quote @ (b'"' | b'\'') => {
                    let close = rest[ix + 1..].find(*quote as char)? + ix + 1;
                    value = rest[ix + 1..close].to_owned();
                    ix = close + 1;
                }
                _ => {
                    let start = ix;
                    while bytes
                        .get(ix)
                        .is_some_and(|c| !c.is_ascii_whitespace() && *c != b'>')
                    {
                        ix += 1;
                    }
                    value = rest[start..ix].to_owned();
                }
            }
        }
        if !attrs.iter().any(|(name, _)| *name == attr) {
            attrs.push((attr, value));
        }
    }
}

/// An element of the tree, which holds markdown blocks beside HTML.
struct El {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Dom>,
    /// The element in the source, from its start tag to its end tag; the
    /// whole HTML block where a tag couldn't be followed.
    source: Range<usize>,
}

enum Dom {
    El(El),
    /// HTML text as written, its character references undecoded.
    Text {
        raw: String,
        source: Range<usize>,
        /// `source` is `raw`'s bytes; otherwise it is the HTML block the
        /// text is in.
        exact: bool,
    },
    Block(Block, Node),
}

impl Dom {
    fn source(&self) -> Option<Range<usize>> {
        let source = match self {
            Dom::El(el) => &el.source,
            Dom::Text { source, .. } => source,
            Dom::Block(_, node) => &node.source,
        };
        (source.start < source.end).then(|| source.clone())
    }

    /// Whether this starts a block, or holds one, so that it can't flow
    /// in a line.
    fn blocky(&self) -> bool {
        match self {
            Dom::Block(..) => true,
            Dom::Text { .. } => false,
            Dom::El(el) if DROPPED.contains(&el.name.as_str()) => false,
            Dom::El(el) => BLOCK.contains(&el.name.as_str()) || el.children.iter().any(Dom::blocky),
        }
    }
}

/// Extends `range` to cover `other`; an empty `range` becomes `other`.
fn cover(range: &mut Range<usize>, other: Range<usize>) {
    if range.start >= range.end {
        *range = other;
    } else if other.start < other.end {
        range.start = range.start.min(other.start);
        range.end = range.end.max(other.end);
    }
}

impl El {
    fn new(name: &str, attrs: Vec<(String, String)>, source: Range<usize>) -> Self {
        El {
            name: name.to_owned(),
            attrs,
            children: Vec::new(),
            source,
        }
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(attr, _)| attr == name)
            .map(|(_, value)| value.as_str())
    }

    fn align(&self) -> Alignment {
        match self.attr("align").map(str::to_ascii_lowercase).as_deref() {
            Some("left" | "justify") => Alignment::Left,
            Some("center" | "middle") => Alignment::Center,
            Some("right") => Alignment::Right,
            _ => Alignment::None,
        }
    }

    fn valign(&self) -> Option<VAlign> {
        match self.attr("valign")?.to_ascii_lowercase().trim() {
            "top" => Some(VAlign::Top),
            "middle" | "center" => Some(VAlign::Middle),
            "bottom" => Some(VAlign::Bottom),
            "baseline" => Some(VAlign::Baseline),
            _ => None,
        }
    }

    fn push(&mut self, dom: Dom) {
        if let Some(source) = dom.source() {
            cover(&mut self.source, source);
        }
        self.children.push(dom);
    }
}

/// The open elements while the tree is built, outermost first.
struct Tree {
    stack: Vec<El>,
}

impl Tree {
    fn new() -> Self {
        Tree {
            stack: vec![El::new("", Vec::new(), 0..0)],
        }
    }

    fn append(&mut self, dom: Dom) {
        self.stack
            .last_mut()
            .expect("the root stays open")
            .push(dom);
    }

    fn pop(&mut self) {
        let el = self.stack.pop().expect("the root stays open");
        self.append(Dom::El(el));
    }

    /// Closes the innermost open element named one of `names`, and those
    /// inside it, unless an element named one of `scope` is opened inside
    /// it.
    fn close_open(&mut self, names: &[&str], scope: &[&str]) {
        for ix in (1..self.stack.len()).rev() {
            let name = self.stack[ix].name.as_str();
            if names.contains(&name) {
                while self.stack.len() > ix {
                    self.pop();
                }
                return;
            }
            if scope.contains(&name) {
                return;
            }
        }
    }

    /// Opens `el`, first closing what its start tag implicitly ends.
    fn open(&mut self, el: El) {
        let name = el.name.as_str();
        match name {
            "td" | "th" => self.close_open(&["td", "th"], &["table"]),
            "tr" => self.close_open(&["tr"], &["table"]),
            "thead" | "tbody" | "tfoot" => {
                self.close_open(&["thead", "tbody", "tfoot"], &["table"])
            }
            "li" => self.close_open(&["li"], &["ul", "ol"]),
            "dt" | "dd" => self.close_open(&["dt", "dd"], &["dl"]),
            _ => {}
        }
        if CLOSES_P.contains(&name) {
            self.close_open(&["p"], &["table", "td", "th", "caption"]);
        }
        if VOID.contains(&name) {
            self.append(Dom::El(el));
        } else {
            self.stack.push(el);
        }
    }

    /// Closes the innermost open element named `name`, and those inside
    /// it; an end tag with no open element is ignored.
    fn close(&mut self, name: &str, source: Range<usize>) {
        let Some(ix) = self.stack.iter().rposition(|el| el.name == name) else {
            return;
        };
        if ix == 0 {
            return;
        }
        cover(&mut self.stack[ix].source, source);
        while self.stack.len() > ix {
            self.pop();
        }
    }

    fn finish(mut self) -> El {
        while self.stack.len() > 1 {
            self.pop();
        }
        self.stack.pop().expect("the root stays open")
    }
}

/// Where each line of an HTML node's literal is in the source.
struct LiteralMap {
    /// Each line's start in the literal, its length with its line ending,
    /// and its start in the source if it was found there.
    lines: Vec<(usize, usize, Option<usize>)>,
    /// The node in the source.
    node: Range<usize>,
}

/// Text style and link that apply inside an element.
#[derive(Clone, Default)]
pub(super) struct Style {
    span: SpanStyle,
    link: Option<String>,
}

impl Style {
    /// The style inside `el`, inside this one.
    fn inside(&self, el: &El, walk: &Walk) -> Style {
        let mut style = self.clone();
        let span = &mut style.span;
        match el.name.as_str() {
            "strong" | "b" => span.strong = true,
            "em" | "i" | "cite" | "dfn" | "var" => span.emph = true,
            "del" | "s" | "strike" => span.strike = true,
            "ins" => span.underline = true,
            "code" | "tt" | "kbd" | "samp" => span.code = true,
            "a" => {
                if let Some(href) = el
                    .attr("href")
                    .map(|href| walk.decode_entities(href.trim()))
                    .filter(|href| safe_url(href))
                {
                    style.link = Some(href);
                }
            }
            _ => {}
        }
        style
    }

    /// This style merged onto markdown's `span` and `link`: markdown's
    /// emphasis and link apply as well.
    pub(super) fn over(&self, span: SpanStyle, link: Option<&str>) -> (SpanStyle, Option<String>) {
        let mine = self.span;
        let span = SpanStyle {
            strong: span.strong || mine.strong,
            emph: span.emph || mine.emph,
            strike: span.strike || mine.strike,
            code: span.code || mine.code,
            underline: span.underline || mine.underline,
        };
        (span, link.map(str::to_owned).or_else(|| self.link.clone()))
    }
}

/// Whether GitHub keeps a link or image URL: a relative one, or one with
/// a web or mail scheme.
fn safe_url(url: &str) -> bool {
    let scheme_end = url.find([':', '/', '?', '#']);
    match scheme_end {
        Some(ix) if url.as_bytes()[ix] == b':' => {
            let scheme = url[..ix].to_ascii_lowercase();
            ["http", "https", "mailto"].contains(&scheme.as_str())
        }
        _ => true,
    }
}

/// Inline content being collected into one paragraph.
#[derive(Default)]
struct Para {
    inline: Inline,
    /// Collapsed whitespace not yet written, written as a space before
    /// the next text unless a line ends first.
    pending: Option<(Range<usize>, Style)>,
    source: Range<usize>,
    /// Inside `<pre>`, where whitespace is kept.
    pre: bool,
}

impl Para {
    fn ends_line(&self) -> bool {
        self.inline
            .spans
            .last()
            .is_none_or(|span| span.image.is_none() && span.text.ends_with('\n'))
    }
}

/// Text inside an open inline HTML element of a markdown paragraph.
pub(super) type OpenTags = Vec<(String, Style)>;

impl Walk<'_> {
    /// `parent`'s blocks with its HTML blocks rendered.
    pub(super) fn html_blocks<'a>(&self, parent: &'a AstNode<'a>) -> (Vec<Block>, Vec<Node>) {
        let mut tree = Tree::new();
        for node in parent.children() {
            match &node.data().value {
                NodeValue::HtmlBlock(html) => self.feed(&mut tree, &html.literal, node),
                _ => {
                    if let Some((block, map)) = self.block(node) {
                        tree.append(Dom::Block(block, map));
                    }
                }
            }
        }
        self.flow(tree.finish().children).into_iter().unzip()
    }

    /// Adds an HTML block's tags and text to `tree`.
    fn feed<'a>(&self, tree: &mut Tree, literal: &str, node: &'a AstNode<'a>) {
        let map = self.literal_map(literal, node);
        for token in tokenize(literal) {
            match token {
                Token::Start(tag, range) => {
                    let (source, _) = self.literal_source(&map, literal, range);
                    tree.open(El::new(&tag.name, tag.attrs, source));
                }
                Token::End(name, range) => {
                    let (source, _) = self.literal_source(&map, literal, range);
                    match name.as_str() {
                        // `</br>` is read as `<br>`.
                        "br" => tree.append(Dom::El(El::new("br", Vec::new(), source))),
                        _ => tree.close(&name, source),
                    }
                }
                Token::Text(range) => {
                    let mut start = range.start;
                    for line in literal[range.clone()].split_inclusive('\n') {
                        let line_range = start..start + line.len();
                        start = line_range.end;
                        let (source, exact) = self.literal_source(&map, literal, line_range);
                        tree.append(Dom::Text {
                            raw: line.to_owned(),
                            source,
                            exact,
                        });
                    }
                }
            }
        }
    }

    fn literal_map<'a>(&self, literal: &str, node: &'a AstNode<'a>) -> LiteralMap {
        let range = self.range(node);
        if !self.mapped {
            return LiteralMap {
                lines: Vec::new(),
                node: range,
            };
        }
        let first = node.data().sourcepos.start.line;
        let mut lines = Vec::new();
        let mut at = 0;
        for (ix, line) in literal.split_inclusive('\n').enumerate() {
            let content = line.strip_suffix('\n').unwrap_or(line);
            let start = if ix == 0 && self.source[range.start..].starts_with(content) {
                Some(range.start)
            } else {
                self.line_end(first + ix).and_then(|end| {
                    self.source[..end]
                        .ends_with(content)
                        .then(|| end - content.len())
                })
            };
            lines.push((at, line.len(), start));
            at += line.len();
        }
        LiteralMap { lines, node: range }
    }

    /// Where the 1-based source line `line`'s content ends, before its
    /// line ending.
    fn line_end(&self, line: usize) -> Option<usize> {
        line.checked_sub(1).and_then(|ix| self.lines.get(ix))?;
        let next = self.lines.get(line).copied().unwrap_or(self.source.len());
        Some(match self.source[..next].ends_with('\n') {
            true => next - 1,
            false => next,
        })
    }

    /// Where `range` of a literal is in the source, and whether it is
    /// there exactly; otherwise the whole node.
    fn literal_source(
        &self,
        map: &LiteralMap,
        literal: &str,
        range: Range<usize>,
    ) -> (Range<usize>, bool) {
        let found = map.lines.iter().find_map(|&(start, len, source)| {
            let source = source?;
            (start <= range.start && range.end <= start + len)
                .then(|| source + range.start - start..source + range.end - start)
        });
        match found {
            Some(source) if self.source.get(source.clone()) == literal.get(range) => (source, true),
            _ => (map.node.clone(), false),
        }
    }

    /// `raw` with its character references decoded.
    pub(super) fn decode_entities(&self, raw: &str) -> String {
        if !raw.contains('&') {
            return raw.to_owned();
        }
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(amp) = rest.find('&') {
            out.push_str(&rest[..amp]);
            rest = &rest[amp..];
            let reference = rest.find(';').filter(|&semi| {
                semi > 1
                    && semi <= 32
                    && rest[1..semi]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '#')
            });
            match reference.and_then(|semi| Some((semi, self.decode(&rest[..=semi])?))) {
                Some((semi, decoded)) => {
                    out.push_str(&decoded);
                    rest = &rest[semi + 1..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// Converts the children of a block container to blocks: runs of
    /// inline content become paragraphs.
    fn flow(&self, children: Vec<Dom>) -> Vec<(Block, Node)> {
        let mut out = Vec::new();
        let mut para = Para::default();
        for child in children {
            match child {
                Dom::Block(block, node) => {
                    self.end_para(&mut para, &mut out);
                    out.push((block, node));
                }
                child if child.blocky() => {
                    self.end_para(&mut para, &mut out);
                    if let Dom::El(el) = child {
                        out.extend(self.element(el));
                    }
                }
                child => self.para_child(&mut para, child, &Style::default()),
            }
        }
        self.end_para(&mut para, &mut out);
        out
    }

    fn end_para(&self, para: &mut Para, out: &mut Vec<(Block, Node)>) {
        let source = para.source.clone();
        if let Some(inline) = self.finish(std::mem::take(para)) {
            out.push((
                Block::Paragraph(inline.spans),
                Node {
                    source,
                    pieces: inline.pieces.pieces,
                    ..Node::default()
                },
            ));
        }
    }

    /// The paragraph's content without a line break that ends it, if it
    /// shows anything.
    fn finish(&self, mut para: Para) -> Option<Inline> {
        let inline = &mut para.inline;
        let len: usize = inline.spans.iter().map(|span| span.text.len()).sum();
        if let Some(last) = inline.spans.last_mut()
            && last.image.is_none()
            && last.text.ends_with('\n')
        {
            last.text.pop();
            if last.text.is_empty() {
                inline.spans.pop();
            }
            inline.pieces.clip(len - 1);
        }
        (!inline.spans.is_empty()).then_some(para.inline)
    }

    fn para_child(&self, para: &mut Para, child: Dom, style: &Style) {
        match child {
            Dom::Text { raw, source, exact } => self.para_text(para, &raw, source, exact, style),
            Dom::El(el) => self.para_element(para, el, style),
            // Blocks never flow in a line.
            Dom::Block(..) => {}
        }
    }

    fn para_element(&self, para: &mut Para, el: El, style: &Style) {
        match el.name.as_str() {
            name if DROPPED.contains(&name) => {}
            "br" => {
                para.pending = None;
                self.para_push(para, "\n", el.source, false, style);
            }
            "img" => self.para_image(para, &el, None, style),
            "picture" => {
                let img = el.children.iter().find_map(|child| match child {
                    Dom::El(img) if img.name == "img" => Some(img),
                    _ => None,
                });
                if let Some(img) = img {
                    self.para_image(para, img, Some(&el), style);
                }
            }
            _ => {
                let style = style.inside(&el, self);
                for child in el.children {
                    self.para_child(para, child, &style);
                }
            }
        }
    }

    fn para_text(
        &self,
        para: &mut Para,
        raw: &str,
        source: Range<usize>,
        exact: bool,
        style: &Style,
    ) {
        let part = |range: Range<usize>| match exact {
            true => source.start + range.start..source.start + range.end,
            false => source.clone(),
        };
        if para.pre {
            // A newline right after `<pre>` is not content.
            let skip = usize::from(para.inline.spans.is_empty() && raw.starts_with('\n'));
            let text = self.decode_entities(&raw[skip..]);
            let src = part(skip..raw.len());
            self.para_push(para, &text, src, exact, style);
            return;
        }
        let mut at = 0;
        while at < raw.len() {
            let space = raw[at..].starts_with(is_html_space);
            let len = raw[at..]
                .find(|c| is_html_space(c) != space)
                .unwrap_or(raw.len() - at);
            let range = at..at + len;
            at += len;
            if space {
                match &mut para.pending {
                    Some((pending, _)) => cover(pending, part(range)),
                    None => para.pending = Some((part(range), style.clone())),
                }
            } else {
                self.flush_space(para);
                let text = self.decode_entities(&raw[range.clone()]);
                self.para_push(para, &text, part(range), exact, style);
            }
        }
    }

    /// Writes collapsed whitespace as a space, unless it would start a
    /// line.
    fn flush_space(&self, para: &mut Para) {
        if let Some((source, style)) = para.pending.take()
            && !para.ends_line()
        {
            let exact = self.source.get(source.clone()) == Some(" ");
            self.para_push(para, " ", source, exact, &style);
        }
    }

    /// Appends `text` from `source`; when `exact`, `source` is the text as
    /// written, character references included.
    fn para_push(
        &self,
        para: &mut Para,
        text: &str,
        source: Range<usize>,
        exact: bool,
        style: &Style,
    ) {
        if text.is_empty() {
            return;
        }
        push_span(
            &mut para.inline.spans,
            text,
            style.span,
            style.link.as_deref(),
        );
        if self.mapped {
            cover(&mut para.source, source.clone());
            let pieces = &mut para.inline.pieces;
            if exact {
                let decode = |reference: &str| self.decode(reference);
                let lex = Lex {
                    entity: Some(&decode),
                    ..Lex::EXACT
                };
                pieces.lexed(text, source, self.source, lex);
            } else {
                pieces.push(text.len(), source, false);
            }
        }
    }

    fn para_image(&self, para: &mut Para, img: &El, picture: Option<&El>, style: &Style) {
        self.flush_space(para);
        let alt = img
            .attr("alt")
            .map(|alt| self.decode_entities(alt))
            .unwrap_or_default();
        let Some(image) = self.image(img, picture) else {
            self.para_push(para, &alt, img.source.clone(), false, style);
            return;
        };
        let link = style.link.clone().or_else(|| Some(image.src.clone()));
        if self.mapped {
            cover(&mut para.source, img.source.clone());
            para.inline
                .pieces
                .push(alt.len(), img.source.clone(), false);
        }
        para.inline.spans.push(Span {
            text: alt,
            style: style.span,
            link,
            image: Some(Box::new(image)),
        });
    }

    /// The image an `<img>` shows, inside `picture` if it is in one.
    fn image(&self, img: &El, picture: Option<&El>) -> Option<Image> {
        let url = |value: &str| {
            let url = self.decode_entities(value.trim());
            (!url.is_empty() && safe_url(&url)).then_some(url)
        };
        let src = url(img.attr("src")?)?;
        let mut image = Image {
            src,
            dark: None,
            light: None,
            width: img.attr("width").and_then(Dimension::parse),
            height: img.attr("height").and_then(Dimension::parse),
            // Browsers apply `valign` to an image as they do `align`.
            align: match img
                .attr("align")
                .or_else(|| img.attr("valign"))
                .map(|align| align.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("middle" | "absmiddle" | "center") => VAlign::Middle,
                Some("top" | "texttop") => VAlign::Top,
                Some("bottom" | "absbottom") => VAlign::Bottom,
                _ => VAlign::Baseline,
            },
        };
        for child in picture.map_or(&[][..], |picture| &picture.children) {
            let Dom::El(source) = child else { continue };
            if source.name != "source" {
                continue;
            }
            let media: String = source
                .attr("media")
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            let srcset = source
                .attr("srcset")
                .and_then(|srcset| srcset.split(',').next())
                .and_then(|first| first.split_whitespace().next())
                .and_then(url);
            if media.contains("prefers-color-scheme:dark") {
                image.dark = image.dark.or(srcset);
            } else if media.contains("prefers-color-scheme:light") {
                image.light = image.light.or(srcset);
            }
        }
        Some(image)
    }

    /// The blocks of an element that starts or holds blocks.
    fn element(&self, el: El) -> Vec<(Block, Node)> {
        let align = el.align();
        let source = el.source.clone();
        let level = match el.name.as_str() {
            "h1" => Some(1),
            "h2" => Some(2),
            "h3" => Some(3),
            "h4" => Some(4),
            "h5" => Some(5),
            "h6" => Some(6),
            _ => None,
        };
        let inline = !el.children.iter().any(Dom::blocky);
        match el.name.as_str() {
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if inline => {
                let mut para = Para::default();
                for child in el.children {
                    self.para_child(&mut para, child, &Style::default());
                }
                let Some(inline) = self.finish(para) else {
                    return Vec::new();
                };
                let block = match level {
                    Some(level) => Block::Heading {
                        level,
                        spans: inline.spans,
                    },
                    None => Block::Paragraph(inline.spans),
                };
                let node = Node {
                    source: source.clone(),
                    pieces: inline.pieces.pieces,
                    ..Node::default()
                };
                aligned(align, vec![(block, node)], source)
            }
            "blockquote" => {
                let (blocks, children) = self.flow(el.children).into_iter().unzip();
                vec![(
                    Block::Quote(blocks),
                    Node {
                        source,
                        children,
                        ..Node::default()
                    },
                )]
            }
            "pre" => {
                let mut para = Para {
                    pre: true,
                    ..Para::default()
                };
                for child in el.children {
                    self.pre_child(&mut para, child);
                }
                let mut inline = para.inline;
                let mut text: String = inline.spans.iter().map(|span| span.text.as_str()).collect();
                if text.ends_with('\n') {
                    text.pop();
                    inline.pieces.clip(text.len());
                }
                vec![(
                    Block::Code { lang: None, text },
                    Node {
                        source,
                        pieces: inline.pieces.pieces,
                        ..Node::default()
                    },
                )]
            }
            "hr" => vec![(
                Block::Rule,
                Node {
                    source,
                    ..Node::default()
                },
            )],
            "ul" | "ol" => self.list(el),
            "table" => self.grid(el),
            "details" => self.details(el),
            _ => aligned(align, self.flow(el.children), source),
        }
    }

    /// Text inside `<pre>`, as written; elements keep only their text.
    fn pre_child(&self, para: &mut Para, child: Dom) {
        match child {
            Dom::Text { raw, source, exact } => {
                self.para_text(para, &raw, source, exact, &Style::default())
            }
            Dom::El(el) if el.name == "br" => {
                self.para_push(para, "\n", el.source, false, &Style::default())
            }
            Dom::El(el) if DROPPED.contains(&el.name.as_str()) => {}
            Dom::El(el) => {
                for child in el.children {
                    self.pre_child(para, child);
                }
            }
            Dom::Block(..) => {}
        }
    }

    fn list(&self, el: El) -> Vec<(Block, Node)> {
        let start = (el.name == "ol").then(|| {
            el.attr("start")
                .and_then(|start| start.trim().parse().ok())
                .unwrap_or(1)
        });
        let mut items: Vec<(Vec<Dom>, Range<usize>)> = Vec::new();
        for child in el.children {
            match child {
                Dom::El(li) if li.name == "li" => items.push((li.children, li.source)),
                Dom::Text { ref raw, .. } if raw.trim_matches(is_html_space).is_empty() => {}
                child => match items.last_mut() {
                    Some((children, _)) => children.push(child),
                    None => {
                        let source = child.source().unwrap_or_default();
                        items.push((vec![child], source));
                    }
                },
            }
        }
        if items.is_empty() {
            return Vec::new();
        }
        let tight = !items.iter().any(|(children, _)| {
            children.iter().any(|child| match child {
                Dom::El(el) => el.name == "p",
                Dom::Block(block, _) => matches!(block, Block::Paragraph(_)),
                Dom::Text { .. } => false,
            })
        });
        let (items, nodes) = items
            .into_iter()
            .map(|(children, source)| {
                let (blocks, children) = self.flow(children).into_iter().unzip();
                let node = Node {
                    source,
                    children,
                    ..Node::default()
                };
                (ListItem { task: None, blocks }, node)
            })
            .unzip();
        vec![(
            Block::List(List {
                start,
                tight,
                items,
            }),
            Node {
                source: el.source,
                children: nodes,
                ..Node::default()
            },
        )]
    }

    fn grid(&self, table: El) -> Vec<(Block, Node)> {
        let mut rows = Vec::new();
        collect_rows(table.children, &mut rows);
        let (rows, nodes): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|tr| {
                let row_align = tr.align();
                let row_valign = tr.valign();
                let (cells, cell_nodes) = tr
                    .children
                    .into_iter()
                    .filter_map(|cell| match cell {
                        Dom::El(td) if td.name == "td" || td.name == "th" => Some(td),
                        _ => None,
                    })
                    .map(|td| {
                        let header = td.name == "th";
                        let align = match td.align() {
                            Alignment::None => row_align,
                            align => align,
                        };
                        let valign = td.valign().or(row_valign).unwrap_or(VAlign::Middle);
                        let width = td.attr("width").and_then(Dimension::parse);
                        let colspan = td
                            .attr("colspan")
                            .and_then(|span| span.trim().parse::<u16>().ok())
                            .unwrap_or(1)
                            .clamp(1, 1000);
                        let source = td.source.clone();
                        let (blocks, children) = self.flow(td.children).into_iter().unzip();
                        let cell = GridCell {
                            header,
                            align,
                            valign,
                            width,
                            colspan,
                            blocks,
                        };
                        let node = Node {
                            source,
                            children,
                            ..Node::default()
                        };
                        (cell, node)
                    })
                    .unzip();
                let node = Node {
                    source: tr.source,
                    children: cell_nodes,
                    ..Node::default()
                };
                (cells, node)
            })
            .filter(|(cells, _): &(Vec<GridCell>, Node)| !cells.is_empty())
            .unzip();
        if rows.is_empty() {
            return Vec::new();
        }
        vec![(
            Block::Grid(Grid { rows }),
            Node {
                source: table.source,
                children: nodes,
                ..Node::default()
            },
        )]
    }

    /// A `<details>` element: its summary after a disclosure triangle, and
    /// its content when it is open.
    fn details(&self, el: El) -> Vec<(Block, Node)> {
        let open = el.attr("open").is_some();
        let marker = if open { "▾ " } else { "▸ " };
        let mut summary = None;
        let mut rest = Vec::new();
        for child in el.children {
            match child {
                Dom::El(child) if summary.is_none() && child.name == "summary" => {
                    summary = Some(child)
                }
                child => rest.push(child),
            }
        }
        let summary = summary.unwrap_or_else(|| {
            let mut summary = El::new("summary", Vec::new(), el.source.clone());
            summary.children.push(Dom::Text {
                raw: "Details".to_owned(),
                source: el.source.clone(),
                exact: false,
            });
            summary
        });
        let marker_source = summary.source.clone();
        let mut out = if summary.children.iter().any(Dom::blocky) {
            self.flow(summary.children)
        } else {
            let source = summary.source.clone();
            let mut para = Para::default();
            for child in summary.children {
                self.para_child(&mut para, child, &Style::default());
            }
            self.finish(para)
                .map(|inline| {
                    let node = Node {
                        source,
                        pieces: inline.pieces.pieces,
                        ..Node::default()
                    };
                    (Block::Paragraph(inline.spans), node)
                })
                .into_iter()
                .collect()
        };
        let marked = match out.first_mut() {
            Some((Block::Paragraph(spans) | Block::Heading { spans, .. }, node)) => {
                spans.insert(0, plain(marker));
                node.shift_text(marker.len());
                if self.mapped {
                    node.pieces.insert(
                        0,
                        Piece {
                            text: 0..marker.len(),
                            source: marker_source.clone(),
                            exact: false,
                        },
                    );
                }
                true
            }
            _ => false,
        };
        if !marked {
            let mut pieces = Pieces::default();
            if self.mapped {
                pieces.push(marker.len(), marker_source.clone(), false);
            }
            let node = Node {
                source: marker_source,
                pieces: pieces.pieces,
                ..Node::default()
            };
            out.insert(0, (Block::Paragraph(vec![plain(marker)]), node));
        }
        if open {
            out.extend(self.flow(rest));
        }
        out
    }

    /// Applies an inline HTML node of a markdown paragraph: a tag opens or
    /// closes a style, and an image or line break shows.
    pub(super) fn inline_html(
        &self,
        html: &str,
        source: Range<usize>,
        style: SpanStyle,
        link: Option<&str>,
        out: &mut Inline,
    ) {
        for token in tokenize(html) {
            let open = out
                .open
                .last()
                .map(|(_, style)| style.clone())
                .unwrap_or_default();
            match token {
                Token::Start(tag, _) => {
                    let el = El::new(&tag.name, tag.attrs, source.clone());
                    match el.name.as_str() {
                        "br" => {
                            let (style, link) = open.over(style, link);
                            push_span(&mut out.spans, "\n", style, link.as_deref());
                            if self.mapped {
                                out.pieces.whole("\n", source.clone(), self.source);
                            }
                        }
                        "img" => {
                            let (span, link) = open.over(style, link);
                            let mut para = Para {
                                inline: std::mem::take(out),
                                ..Para::default()
                            };
                            let style = Style { span, link };
                            self.para_image(&mut para, &el, None, &style);
                            *out = para.inline;
                        }
                        name if VOID.contains(&name) => {}
                        _ => {
                            let inside = open.inside(&el, self);
                            out.open.push((el.name, inside));
                        }
                    }
                }
                Token::End(name, _) => {
                    if let Some(ix) = out.open.iter().rposition(|(open, _)| *open == name) {
                        out.open.truncate(ix);
                    }
                }
                Token::Text(_) => {}
            }
        }
    }
}

/// Puts `blocks` in a [`Block::Div`] that aligns them, unless `align` is
/// none.
fn aligned(
    align: Alignment,
    blocks: Vec<(Block, Node)>,
    source: Range<usize>,
) -> Vec<(Block, Node)> {
    if align == Alignment::None || blocks.is_empty() {
        return blocks;
    }
    let (blocks, children) = blocks.into_iter().unzip();
    vec![(
        Block::Div { align, blocks },
        Node {
            source,
            children,
            ..Node::default()
        },
    )]
}

/// The rows of a table, through its row groups; cells outside a row form
/// one.
fn collect_rows(children: Vec<Dom>, rows: &mut Vec<El>) {
    let mut loose: Option<El> = None;
    for child in children {
        match child {
            Dom::El(el) if el.name == "tr" => {
                rows.extend(loose.take());
                rows.push(el);
            }
            Dom::El(el) if ["thead", "tbody", "tfoot"].contains(&el.name.as_str()) => {
                rows.extend(loose.take());
                collect_rows(el.children, rows);
            }
            Dom::El(el) if el.name == "td" || el.name == "th" => {
                let row = loose.get_or_insert_with(|| El::new("tr", Vec::new(), el.source.clone()));
                row.push(Dom::El(el));
            }
            _ => {}
        }
    }
    rows.extend(loose);
}

fn is_html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn plain(text: &str) -> Span {
    Span {
        text: text.to_owned(),
        style: SpanStyle::default(),
        link: None,
        image: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(html: &str) -> Vec<String> {
        tokenize(html)
            .into_iter()
            .map(|token| match token {
                Token::Start(tag, _) => format!(
                    "<{}{}>",
                    tag.name,
                    tag.attrs
                        .iter()
                        .map(|(name, value)| format!(" {name}={value:?}"))
                        .collect::<String>()
                ),
                Token::End(name, _) => format!("</{name}>"),
                Token::Text(range) => format!("{:?}", &html[range]),
            })
            .collect()
    }

    #[test]
    fn tokenizes_tags_text_and_comments() {
        assert_eq!(
            tags(
                "<P Align=center>\n<!-- c -->a &amp; b<br/><IMG src='x.png' alt=\"A > B\" hidden></p>"
            ),
            [
                "<p align=\"center\">",
                "\"\\n\"",
                "\"a &amp; b\"",
                "<br>",
                "<img src=\"x.png\" alt=\"A > B\" hidden=\"\">",
                "</p>",
            ]
        );
    }

    #[test]
    fn a_lone_angle_bracket_is_text() {
        assert_eq!(tags("1 < 2 <3"), ["\"1 < 2 <3\""]);
    }

    #[test]
    fn raw_text_elements_hide_their_content() {
        assert_eq!(
            tags("<script>if (a<b) {}</script>after"),
            ["<script>", "</script>", "\"after\""]
        );
    }

    #[test]
    fn reads_dimensions() {
        assert_eq!(Dimension::parse("48"), Some(Dimension::Pixels(48)));
        assert_eq!(Dimension::parse(" 50% "), Some(Dimension::Percent(50)));
        assert_eq!(Dimension::parse("12.5px"), Some(Dimension::Pixels(12)));
        assert_eq!(Dimension::parse("auto"), None);
    }

    #[test]
    fn keeps_only_safe_urls() {
        assert!(safe_url("docs/a.png"));
        assert!(safe_url("https://example.com/a:b"));
        assert!(safe_url("#install"));
        assert!(!safe_url("javascript:alert(1)"));
        assert!(!safe_url("data:image/png;base64,AAAA"));
    }
}
