//! Platform-neutral block tree for message bodies.
//!
//! Each target syntax (GitHub markdown, Markdown with Slack's line rules,
//! plain text) parses into the same [`Document`]; renderers and exporters
//! read the tree without knowing which syntax it came from. The tree holds
//! structure and semantics only, no colors, sizes or fonts.

mod emoji;
pub mod format;
pub mod frontmatter;
pub use emoji::replace_shortcodes;
pub mod github;
pub mod highlight;
pub mod plain;
pub mod rich;
pub mod rich_text;
mod shiki;
pub mod slack;
pub mod source_map;
pub mod texty;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading {
        /// 1 to 6.
        level: u8,
        spans: Vec<Span>,
    },
    List(List),
    Quote(Vec<Block>),
    Alert {
        kind: AlertKind,
        blocks: Vec<Block>,
    },
    Code {
        /// First word of the fence info string, if any; in Slack, the word
        /// alone on the opening fence's line, as written.
        lang: Option<String>,
        /// The code without a trailing newline.
        text: String,
    },
    Table(Table),
    Rule,
    /// HTML that holds blocks and aligns them, such as
    /// `<p align="center">` or `<div align="right">`.
    Div {
        align: Alignment,
        blocks: Vec<Block>,
    },
    /// An HTML table, whose cells hold blocks.
    Grid(Grid),
    /// Raw HTML shown as written, by parsers that don't render HTML.
    Html(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    /// Number of the first item for ordered lists; `None` for bullet lists.
    pub start: Option<u64>,
    /// Tight lists have no blank lines between items.
    pub tight: bool,
    pub items: Vec<ListItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// `Some(checked)` for task list items.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    pub fn label(self) -> &'static str {
        match self {
            AlertKind::Note => "Note",
            AlertKind::Tip => "Tip",
            AlertKind::Important => "Important",
            AlertKind::Warning => "Warning",
            AlertKind::Caution => "Caution",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// One entry per column.
    pub alignments: Vec<Alignment>,
    /// Header cells, one per column.
    pub header: Vec<Vec<Span>>,
    /// Body rows; every row has one cell per column.
    pub rows: Vec<Vec<Vec<Span>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

/// An HTML table: rows of cells, each spanning one or more columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    pub rows: Vec<Vec<GridCell>>,
}

impl Grid {
    /// The number of columns: the widest row's, counting spans.
    pub fn columns(&self) -> usize {
        self.rows
            .iter()
            .map(|row| row.iter().map(|cell| usize::from(cell.colspan)).sum())
            .max()
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridCell {
    /// A `<th>`, bold and centered by default.
    pub header: bool,
    pub align: Alignment,
    pub valign: VAlign,
    /// The `width` attribute.
    pub width: Option<Dimension>,
    /// Columns the cell spans, at least 1.
    pub colspan: u16,
    pub blocks: Vec<Block>,
}

/// Vertical alignment of a table cell's content or an inline image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VAlign {
    /// An image's bottom on the text's baseline; a cell's content at its
    /// top.
    #[default]
    Baseline,
    Top,
    Middle,
    Bottom,
}

/// An HTML `width` or `height`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Pixels(u32),
    Percent(u32),
}

impl Dimension {
    /// Reads an attribute value such as `48`, `48px` or `50%`.
    pub fn parse(value: &str) -> Option<Dimension> {
        let value = value.trim();
        let number = |text: &str| {
            let text = text.trim();
            let whole = text.split('.').next()?;
            (!whole.is_empty()).then_some(())?;
            whole.parse::<u32>().ok()
        };
        match value.strip_suffix('%') {
            Some(percent) => number(percent).map(Dimension::Percent),
            None => number(value.strip_suffix("px").unwrap_or(value)).map(Dimension::Pixels),
        }
    }
}

/// An image shown inline, from markdown's `![alt](src)` or HTML's `<img>`.
/// Its span's text is the alt text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// The URL or path as written; a relative path is relative to the
    /// document.
    pub src: String,
    /// What a `<picture>` shows instead in a dark or light color scheme.
    pub dark: Option<String>,
    pub light: Option<String>,
    pub width: Option<Dimension>,
    pub height: Option<Dimension>,
    /// The `align` (or `valign`) attribute's vertical alignment against
    /// the line.
    pub align: VAlign,
}

impl Image {
    /// The source shown in a dark or light color scheme.
    pub fn source(&self, dark: bool) -> &str {
        let themed = if dark { &self.dark } else { &self.light };
        themed.as_deref().unwrap_or(&self.src)
    }
}

/// A run of text with uniform styling. Inline content is a flat sequence of
/// spans; nesting such as a bold word inside a link is expressed by each span
/// carrying all styles that apply to it. Line breaks are `\n` in `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: SpanStyle,
    pub link: Option<String>,
    /// Shown instead of the text, which is its alt text.
    pub image: Option<Box<Image>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpanStyle {
    pub strong: bool,
    pub emph: bool,
    pub strike: bool,
    pub code: bool,
    pub underline: bool,
}

/// Appends `text` to `out`, extending the last span when its style and link
/// match.
/// The file name `url` ends with, decoded, which names an image that has
/// no alt text; `url` itself when it names no file.
pub fn file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    match name.is_empty() {
        true => url.to_owned(),
        false => percent_decode(name),
    }
}

/// `path` with its `%XX` escapes decoded, as a browser requests it.
pub fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut ix = 0;
    while ix < bytes.len() {
        let hex = bytes
            .get(ix + 1..ix + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[ix], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                ix += 3;
            }
            (byte, _) => {
                out.push(byte);
                ix += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn push_span(out: &mut Vec<Span>, text: &str, style: SpanStyle, link: Option<&str>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.style == style
        && last.link.as_deref() == link
        && last.image.is_none()
    {
        last.text.push_str(text);
        return;
    }
    out.push(Span {
        text: text.to_owned(),
        style,
        link: link.map(str::to_owned),
        image: None,
    });
}
