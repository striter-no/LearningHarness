//! Markdown → a small block/inline tree that the GUI renders (text runs, code, math, lists).

use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineKind {
    Text,
    Code,
    /// LaTeX source, rendered as SVG.
    Math,
    /// Image reference (`![alt](figure:name.svg)`), with `link` holding the URL.
    Image,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub kind: InlineKind,
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code { lang: String, text: String },
    List { ordered: bool, start: u64, items: Vec<Vec<Block>> },
    Quote(Vec<Block>),
    /// Display math (`$$...$$`).
    Math(String),
    Rule,
    Table { align: Vec<Alignment>, rows: Vec<Vec<Vec<Inline>>> },
}

#[derive(Clone)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    link: Option<String>,
}

struct ListState {
    ordered: bool,
    start: u64,
    items: Vec<Vec<Block>>,
}

struct TableState {
    align: Vec<Alignment>,
    rows: Vec<Vec<Vec<Inline>>>,
    row: Vec<Vec<Inline>>,
}

struct Builder {
    /// Stack of open containers (document, quote bodies, list item bodies).
    stack: Vec<Vec<Block>>,
    inlines: Vec<Inline>,
    style: Style,
    lists: Vec<ListState>,
    /// `(language, text)` of the code block being collected.
    code: Option<(String, String)>,
    heading: Option<u8>,
    table: Option<TableState>,
    /// Destination URL and collected alt text of an image being parsed.
    image: Option<(String, String)>,
}

impl Builder {
    fn new() -> Self {
        Self { stack: vec![Vec::new()], inlines: Vec::new(), style: Style { bold: false, italic: false, strike: false, link: None }, lists: Vec::new(), code: None, heading: None, table: None, image: None }
    }

    fn push_block(&mut self, block: Block) {
        self.stack.last_mut().expect("stack").push(block);
    }

    /// Merge a text run into the previous one when they share a style (keeps element counts low).
    fn push_text(&mut self, text: &str) {
        let s = self.style.clone();
        if let Some(last) = self.inlines.last_mut() {
            if last.kind == InlineKind::Text && last.bold == s.bold && last.italic == s.italic && last.strike == s.strike && last.link == s.link {
                last.text.push_str(text);
                return;
            }
        }
        self.inlines.push(Inline { kind: InlineKind::Text, text: text.to_string(), bold: s.bold, italic: s.italic, strike: s.strike, link: s.link.clone() });
    }

    fn push_inline(&mut self, kind: InlineKind, text: &str) {
        let s = self.style.clone();
        self.inlines.push(Inline { kind, text: text.to_string(), bold: s.bold, italic: s.italic, strike: s.strike, link: s.link.clone() });
    }

    fn flush_inlines(&mut self) -> Vec<Inline> {
        std::mem::take(&mut self.inlines)
    }

    /// End the current paragraph (soft line breaks were already turned into spaces).
    fn flush_paragraph(&mut self) {
        let inlines = self.flush_inlines();
        if !inlines.is_empty() {
            self.push_block(Block::Paragraph(inlines));
        }
    }

    fn push_space(&mut self) {
        if let Some(last) = self.inlines.last_mut() {
            if last.kind == InlineKind::Text && !last.text.ends_with(' ') {
                last.text.push(' ');
                return;
            }
        }
        self.push_text(" ");
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Normalise the LaTeX delimiters many models emit (`\[`, `\(`) to the dollar forms the parser knows.
pub fn normalise_math(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut chars = markdown.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && !out.ends_with('\\') {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    out.push_str("$$");
                    continue;
                }
                Some(']') => {
                    chars.next();
                    out.push_str("$$");
                    continue;
                }
                Some('(') | Some(')') => {
                    chars.next();
                    out.push('$');
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
    }
    out
}

pub fn parse(markdown: &str) -> Vec<Block> {
    let text = normalise_math(markdown);
    let mut options = Options::empty();
    options.insert(Options::ENABLE_MATH);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(&text, options);
    let mut b = Builder::new();

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    b.flush_paragraph();
                    b.heading = Some(heading_level(level));
                }
                Tag::BlockQuote(_) => {
                    b.flush_paragraph();
                    b.stack.push(Vec::new());
                }
                Tag::CodeBlock(kind) => {
                    b.flush_paragraph();
                    let lang = match kind {
                        pulldown_cmark::CodeBlockKind::Fenced(lang) => lang.to_string(),
                        pulldown_cmark::CodeBlockKind::Indented => String::new(),
                    };
                    b.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    b.flush_paragraph();
                    b.lists.push(ListState { ordered: start.is_some(), start: start.unwrap_or(1), items: Vec::new() });
                }
                Tag::Item => {
                    b.flush_paragraph();
                    b.stack.push(Vec::new());
                }
                Tag::Table(align) => {
                    b.flush_paragraph();
                    b.table = Some(TableState { align, rows: Vec::new(), row: Vec::new() });
                }
                Tag::TableRow => {
                    if let Some(t) = b.table.as_mut() {
                        t.row.clear();
                    }
                }
                Tag::TableCell => {
                    b.inlines.clear();
                }
                Tag::Emphasis => b.style.italic = true,
                Tag::Strong => b.style.bold = true,
                Tag::Strikethrough => b.style.strike = true,
                Tag::Link { dest_url, .. } => b.style.link = Some(dest_url.to_string()),
                Tag::Image { dest_url, .. } => {
                    b.image = Some((dest_url.to_string(), String::new()));
                }
                Tag::FootnoteDefinition(_) | Tag::DefinitionList | Tag::DefinitionListTitle | Tag::DefinitionListDefinition | Tag::TableHead | Tag::Superscript | Tag::Subscript | Tag::HtmlBlock | Tag::MetadataBlock(_) => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => b.flush_paragraph(),
                TagEnd::Heading(_) => {
                    let inlines = b.flush_inlines();
                    let level = b.heading.take().unwrap_or(1);
                    b.push_block(Block::Heading(level, inlines));
                }
                TagEnd::BlockQuote(_) => {
                    b.flush_paragraph();
                    let blocks = b.stack.pop().unwrap_or_default();
                    b.push_block(Block::Quote(blocks));
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, text)) = b.code.take() {
                        b.push_block(Block::Code { lang, text });
                    }
                }
                TagEnd::List(_) => {
                    b.flush_paragraph();
                    if let Some(list) = b.lists.pop() {
                        b.push_block(Block::List { ordered: list.ordered, start: list.start, items: list.items });
                    }
                }
                TagEnd::Item => {
                    b.flush_paragraph();
                    let item = b.stack.pop().unwrap_or_default();
                    if let Some(list) = b.lists.last_mut() {
                        list.items.push(item);
                    } else {
                        b.stack.last_mut().expect("stack").extend(item);
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = b.table.take() {
                        b.push_block(Block::Table { align: t.align, rows: t.rows });
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    if let Some(t) = b.table.as_mut() {
                        let row = std::mem::take(&mut t.row);
                        if !row.is_empty() {
                            t.rows.push(row);
                        }
                    }
                }
                TagEnd::TableCell => {
                    let cell = b.flush_inlines();
                    if let Some(t) = b.table.as_mut() {
                        t.row.push(cell);
                    }
                }
                TagEnd::Emphasis => b.style.italic = false,
                TagEnd::Strong => b.style.bold = false,
                TagEnd::Strikethrough => b.style.strike = false,
                TagEnd::Link => b.style.link = None,
                TagEnd::Image => {
                    if let Some((url, alt)) = b.image.take() {
                        b.inlines.push(Inline {
                            kind: InlineKind::Image,
                            text: alt.trim().to_string(),
                            bold: b.style.bold,
                            italic: b.style.italic,
                            strike: b.style.strike,
                            link: Some(url),
                        });
                    }
                }
                TagEnd::FootnoteDefinition | TagEnd::DefinitionList | TagEnd::DefinitionListTitle | TagEnd::DefinitionListDefinition | TagEnd::Superscript | TagEnd::Subscript | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_) => {}
            },
            Event::Text(t) => {
                if let Some((_, alt)) = b.image.as_mut() {
                    alt.push_str(&t);
                } else if let Some(code) = b.code.as_mut() {
                    code.1.push_str(&t);
                } else {
                    b.push_text(&t);
                }
            }
            Event::Code(t) => {
                if let Some((_, alt)) = b.image.as_mut() {
                    alt.push_str(&t);
                } else {
                    b.push_inline(InlineKind::Code, &t);
                }
            }
            Event::InlineMath(t) => {
                if let Some((_, alt)) = b.image.as_mut() {
                    alt.push_str(&t);
                } else {
                    b.push_inline(InlineKind::Math, &t);
                }
            }
            Event::DisplayMath(t) => {
                b.flush_paragraph();
                b.push_block(Block::Math(t.to_string()));
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, alt)) = b.image.as_mut() {
                    alt.push(' ');
                } else {
                    b.push_space();
                }
            }
            Event::Rule => {
                b.flush_paragraph();
                b.push_block(Block::Rule);
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                if b.code.is_some() {
                    if let Some(code) = b.code.as_mut() {
                        code.1.push_str(&t);
                    }
                } else {
                    b.push_text(&t);
                }
            }
            Event::FootnoteReference(_) | Event::TaskListMarker(_) => {}
        }
    }
    b.flush_paragraph();
    b.stack.pop().unwrap_or_default()
}

/// Plain text of a markdown string (for places that cannot render formatting).
pub fn plain_text(markdown: &str) -> String {
    fn walk_inlines(out: &mut String, inlines: &[Inline]) {
        // Atoms already carry their own whitespace.
        for i in inlines {
            out.push_str(&i.text);
        }
    }
    fn walk(out: &mut String, blocks: &[Block]) {
        for block in blocks {
            match block {
                Block::Paragraph(i) | Block::Heading(_, i) => walk_inlines(out, i),
                Block::Code { text, .. } | Block::Math(text) => {
                    out.push_str(text);
                    out.push('\n');
                }
                Block::List { items, .. } => {
                    for item in items {
                        walk(out, item);
                    }
                }
                Block::Quote(blocks) => walk(out, blocks),
                Block::Table { rows, .. } => {
                    for row in rows {
                        for cell in row {
                            walk_inlines(out, cell);
                        }
                        out.push('\n');
                    }
                }
                Block::Rule => {}
            }
        }
    }
    let mut out = String::new();
    walk(&mut out, &parse(markdown));
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_lists_code_and_math() {
        let md = "# Title\n\nSome **bold** and *italic* text with $x^2$ inline.\n\n- a\n- b\n\n```rust\nfn main() {}\n```\n\n$$\\int_0^1 x\\,dx$$\n";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 5);
        assert!(matches!(&blocks[0], Block::Heading(1, _)));
        let Block::Paragraph(inlines) = &blocks[1] else { panic!() };
        assert!(inlines.iter().any(|i| i.bold && i.text == "bold"));
        assert!(inlines.iter().any(|i| i.italic && i.text == "italic"));
        assert!(inlines.iter().any(|i| i.kind == InlineKind::Math && i.text == "x^2"));
        assert!(matches!(&blocks[2], Block::List { ordered: false, items, .. } if items.len() == 2));
        assert!(matches!(&blocks[3], Block::Code { text, .. } if text.contains("fn main")));
        assert!(matches!(&blocks[4], Block::Math(_)));
    }

    #[test]
    fn normalises_bracket_math() {
        let blocks = parse("See \\(a+b\\) and \\[c\\]");
        assert!(matches!(&blocks[0], Block::Paragraph(i) if i.iter().any(|x| x.kind == InlineKind::Math && x.text == "a+b")));
        assert!(matches!(&blocks[1], Block::Math(s) if s == "c"));
    }

    #[test]
    fn nested_list_and_tables() {
        let blocks = parse("1. one\n   - nested\n2. two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(matches!(&blocks[0], Block::List { ordered: true, items, .. } if items.len() == 2 && items[0].len() == 2));
        assert!(matches!(&blocks[1], Block::Table { rows, .. } if rows.len() == 2 && rows[1][0][0].text == "1"));
    }

    #[test]
    fn plain_text_strips_formatting() {
        assert_eq!(plain_text("**Hi** there `code`"), "Hi there code");
    }

    #[test]
    fn parses_image_inline() {
        let blocks = parse("![схема](figure:diagram.svg)");
        assert!(matches!(
            &blocks[0],
            Block::Paragraph(inlines)
                if inlines.iter().any(|i| i.kind == InlineKind::Image && i.text == "схема" && i.link.as_deref() == Some("figure:diagram.svg"))
        ));
    }
}
