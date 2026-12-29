//! Markdown → PDF export for wiki articles, rendered with the bundled Typst engine.

use crate::markdown::{Block, Inline, InlineKind};
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use typst::diag::{FileError, FileResult};
use typst::foundations::Bytes;
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

struct PdfWorld {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: FileId,
    source: Source,
    assets: HashMap<String, Vec<u8>>,
}

fn embedded_file(path: &str) -> Option<&'static str> {
    Some(match path {
        "specs/mod.typ" => include_str!("../assets/mitex-specs/mod.typ"),
        "specs/prelude.typ" => include_str!("../assets/mitex-specs/prelude.typ"),
        "specs/latex/standard.typ" => include_str!("../assets/mitex-specs/latex/standard.typ"),
        _ => return None,
    })
}

impl World for PdfWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }
    fn main(&self) -> FileId {
        self.main
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main {
            Ok(self.source.clone())
        } else if let Some(text) = embedded_file(id.vpath().get_without_slash()) {
            Ok(Source::new(id, text.to_string()))
        } else {
            Err(FileError::NotFound(std::path::PathBuf::from(id.vpath().get_with_slash())))
        }
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let path = id.vpath().get_without_slash();
        if let Some(data) = self.assets.get(path) {
            return Ok(Bytes::new(data.clone()));
        }
        match embedded_file(path) {
            Some(text) => Ok(Bytes::new(text.as_bytes())),
            None => Err(FileError::NotFound(std::path::PathBuf::from(id.vpath().get_with_slash()))),
        }
    }
    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }
    fn today(&self, _offset: Option<typst::foundations::Duration>) -> Option<typst::foundations::Datetime> {
        None
    }
}

static LIBRARY: LazyLock<LazyHash<Library>> = LazyLock::new(|| LazyHash::new(Library::builder().build()));

static FONTS: LazyLock<(LazyHash<FontBook>, Vec<Font>)> = LazyLock::new(|| {
    let mut book = FontBook::new();
    let mut fonts = Vec::new();
    let custom: [&[u8]; 5] = [
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
        include_bytes!("../assets/fonts/Inter-Medium.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
        include_bytes!("../assets/fonts/Inter-Bold.ttf"),
        include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    ];
    for data in custom.into_iter().chain(typst_assets::fonts()) {
        if let Some(font) = Font::new(Bytes::new(data), 0) {
            book.push(font.info().clone());
            fonts.push(font);
        }
    }
    (LazyHash::new(book), fonts)
});

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '#' | '*' | '_' | '$' | '<' | '>' | '@' | '[' | ']' | '~' | '`' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn escape_string(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn math_to_typst(latex: &str, display: bool) -> String {
    match mitex::convert_math(latex.trim(), Some(mitex_spec_gen::DEFAULT_SPEC.clone())) {
        Ok(code) => {
            if display {
                format!("#math.equation(block: true, eval(\"$\" + \"{}\" + \"$\", scope: mitex-scope))", escape_string(&code))
            } else {
                format!("#math.equation(block: false, eval(\"$\" + \"{}\" + \"$\", scope: mitex-scope))", escape_string(&code))
            }
        }
        Err(_) => format!("#raw(\"{}\")", escape_string(latex)),
    }
}

fn inline_to_typst(inlines: &[Inline], assets: &mut Vec<(String, Vec<u8>)>, figure_dir: &Path) -> String {
    let mut out = String::new();
    for inline in inlines {
        let mut piece = match inline.kind {
            InlineKind::Text => escape_text(&inline.text),
            InlineKind::Code => format!("#raw(\"{}\")", escape_string(&inline.text)),
            InlineKind::Math => math_to_typst(&inline.text, false),
            InlineKind::Image => {
                let url = inline.link.as_deref().unwrap_or("");
                if let Some(name) = url.strip_prefix("figure:") {
                    if let Some(path) = crate::svg::figure_path(figure_dir, name) {
                        if let Ok(bytes) = std::fs::read(&path) {
                            let virt = format!("asset_{}_{}", assets.len(), name);
                            assets.push((virt.clone(), bytes));
                            format!("#image(\"{}\", width: 80%)", virt)
                        } else {
                            escape_text(&format!("[рисунок: {}]", inline.text))
                        }
                    } else {
                        escape_text(&format!("[рисунок: {}]", inline.text))
                    }
                } else {
                    escape_text(&format!("[{}]", inline.text))
                }
            }
        };
        if inline.kind == InlineKind::Text {
            if inline.strike {
                piece = format!("#strike[{}]", piece);
            }
            if inline.italic {
                piece = format!("#emph[{}]", piece);
            }
            if inline.bold {
                piece = format!("#strong[{}]", piece);
            }
            if let Some(url) = &inline.link {
                piece = format!("#link(\"{}\")[{}]", escape_string(url), piece);
            }
        }
        out.push_str(&piece);
    }
    out
}

fn protect_line_start(s: &str) -> String {
    let trimmed = s.trim_start();
    if trimmed.starts_with('-') || trimmed.starts_with('+') || trimmed.starts_with('=') || trimmed.starts_with('/') {
        format!("\\{}", s)
    } else {
        s.to_string()
    }
}

fn fence_for(text: &str) -> String {
    let mut max = 2usize;
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            max = max.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(max + 1)
}

fn blocks_to_typst(blocks: &[Block], indent: usize, assets: &mut Vec<(String, Vec<u8>)>, figure_dir: &Path, svg_counter: &mut usize) -> String {
    let mut out = String::new();
    let pad = "  ".repeat(indent);
    for block in blocks {
        match block {
            Block::Paragraph(inlines) => {
                let text = inline_to_typst(inlines, assets, figure_dir);
                if !text.trim().is_empty() {
                    out.push_str(&pad);
                    out.push_str(&protect_line_start(&text));
                    out.push_str("\n\n");
                }
            }
            Block::Heading(level, inlines) => {
                let level = (*level).clamp(1, 6) as usize;
                let text = inline_to_typst(inlines, assets, figure_dir);
                out.push_str(&pad);
                out.push_str(&"=".repeat(level));
                out.push(' ');
                out.push_str(&text);
                out.push_str("\n\n");
            }
            Block::Code { lang, text } => {
                if lang.trim().eq_ignore_ascii_case("svg") {
                    if let Ok((svg, _, _)) = crate::svg::validate_svg(text) {
                        let virt = format!("inline_svg_{}.svg", *svg_counter);
                        *svg_counter += 1;
                        assets.push((virt.clone(), svg.into_bytes()));
                        out.push_str(&format!("{}#image(\"{}\", width: 80%)\n\n", pad, virt));
                        continue;
                    }
                }
                let fence = fence_for(text);
                out.push_str(&pad);
                out.push_str(&fence);
                out.push_str(lang.trim());
                out.push('\n');
                out.push_str(text);
                if !text.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&pad);
                out.push_str(&fence);
                out.push_str("\n\n");
            }
            Block::List { ordered, start, items } => {
                for (i, item) in items.iter().enumerate() {
                    let marker = if *ordered { format!("{}.", start + i as u64) } else { "-".to_string() };
                    out.push_str(&pad);
                    out.push_str(&marker);
                    out.push(' ');
                    let mut first = true;
                    for sub in item {
                        match sub {
                            Block::Paragraph(inlines) if first => {
                                out.push_str(&inline_to_typst(inlines, assets, figure_dir));
                                out.push('\n');
                            }
                            other => {
                                if first {
                                    out.push('\n');
                                }
                                out.push_str(&blocks_to_typst(&[other.clone()], indent + 1, assets, figure_dir, svg_counter));
                            }
                        }
                        first = false;
                    }
                    if first {
                        out.push('\n');
                    }
                }
                out.push('\n');
            }
            Block::Quote(blocks) => {
                let inner = blocks_to_typst(blocks, 0, assets, figure_dir, svg_counter);
                out.push_str(&pad);
                out.push_str("#quote(block: true)[\n");
                out.push_str(&inner);
                out.push_str("]\n\n");
            }
            Block::Math(latex) => {
                out.push_str(&pad);
                out.push_str(&math_to_typst(latex, true));
                out.push_str("\n\n");
            }
            Block::Rule => {
                out.push_str(&pad);
                out.push_str("#line(length: 100%)\n\n");
            }
            Block::Table { align, rows } => {
                if rows.is_empty() {
                    continue;
                }
                let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                let aligns: Vec<&str> = (0..cols)
                    .map(|i| match align.get(i).copied().unwrap_or(pulldown_cmark::Alignment::None) {
                        pulldown_cmark::Alignment::Center => "center",
                        pulldown_cmark::Alignment::Right => "right",
                        _ => "left",
                    })
                    .collect();
                out.push_str(&pad);
                out.push_str(&format!("#table(columns: {}, align: ({}),\n", cols, aligns.join(", ")));
                for row in rows {
                    out.push_str(&pad);
                    out.push_str("  ");
                    for c in 0..cols {
                        let empty = Vec::new();
                        let cell = row.get(c).unwrap_or(&empty);
                        out.push('[');
                        out.push_str(&inline_to_typst(cell, assets, figure_dir));
                        out.push_str("], ");
                    }
                    out.push('\n');
                }
                out.push_str(")\n\n");
            }
        }
    }
    out
}

/// Convert article Markdown to a PDF file at `out_path`.
pub fn export_markdown_to_pdf(markdown: &str, figure_dir: &Path, out_path: &Path) -> Result<std::path::PathBuf, String> {
    let blocks = crate::markdown::parse(markdown);
    let mut assets = Vec::new();
    let mut svg_counter = 0usize;
    let body = blocks_to_typst(&blocks, 0, &mut assets, figure_dir, &mut svg_counter);
    let source_text = format!(
        "#import \"specs/mod.typ\": mitex-scope\n#set page(paper: \"a4\", margin: 2cm, numbering: \"1\")\n#set text(font: (\"Inter\", \"New Computer Modern\"), size: 11pt, lang: \"ru\")\n#set par(justify: true, leading: 0.75em)\n#show raw: set text(font: \"JetBrains Mono\", size: 9pt)\n#set heading(numbering: none)\n\n{body}"
    );
    let main = FileId::new(RootedPath::new(VirtualRoot::Project, VirtualPath::new("document.typ").expect("valid path")));
    let world = PdfWorld {
        library: LIBRARY.clone(),
        book: FONTS.0.clone(),
        fonts: FONTS.1.clone(),
        main,
        source: Source::new(main, source_text),
        assets: assets.into_iter().collect(),
    };
    let document = typst::compile::<typst_layout::PagedDocument>(&world).output.map_err(|errors| {
        errors.iter().map(|e| e.message.to_string()).collect::<Vec<_>>().join("; ")
    })?;
    let pdf = typst_pdf::pdf(&document, &typst_pdf::PdfOptions::default()).map_err(|errors| {
        errors.iter().map(|e| e.message.to_string()).collect::<Vec<_>>().join("; ")
    })?;
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(out_path, pdf).map_err(|e| format!("cannot write PDF: {e}"))?;
    Ok(out_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_markdown_to_valid_pdf() {
        let dir = std::env::temp_dir().join(format!("lh-pdf-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("article.pdf");
        let fig = dir.join("diagram.svg");
        std::fs::write(&fig, "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 200 100\"><circle cx=\"100\" cy=\"50\" r=\"30\" stroke=\"black\" fill=\"none\"/></svg>").unwrap();
        let md = "# Тест\n\nПривет, **мир**! Формула $x^2+1$ и список:\n\n- один\n- два\n\n![схема](figure:diagram.svg)\n\n```rust\nfn main() {}\n```";
        let path = export_markdown_to_pdf(md, &dir, &out).unwrap();
        let bytes = std::fs::read(path).unwrap();
        assert!(bytes.starts_with(b"%PDF"), "got {} bytes", bytes.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
