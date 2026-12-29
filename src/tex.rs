//! LaTeX → SVG for display in the GUI.
//!
//! Pipeline: LaTeX math → [`mitex`] → Typst math → [`typst`] layout → SVG. Typst embeds its
//! fonts as paths, so the SVG is self-contained; the GUI renders it as an alpha mask in the
//! text colour, which keeps formulas readable in both themes. The page fill is disabled so the
//! SVG is a pure alpha mask (a white page background would render as a solid block).
//!
//! mitex turns a command it has no alias for into `mitex<name>`; the Typst-side scope that
//! binds those names (the same `mitex-scope` the official `@preview/mitex` package uses) is
//! vendored from the mitex repository under `assets/mitex-specs/` (Apache-2.0) and served to
//! the Typst compiler from memory, so rendering works offline.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use typst::utils::LazyHash;
use typst::LibraryExt;
use typst::diag::{FileError, FileResult};
use typst::foundations::Bytes;
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::World;

/// A rendered formula; dimensions in CSS pixels for the requested font size.
#[derive(Clone, Debug)]
pub struct Formula {
    pub svg: Arc<[u8]>,
    pub width: f32,
    pub height: f32,
}

#[derive(thiserror::Error, Debug)]
pub enum TexError {
    #[error("cannot convert LaTeX: {0}")]
    Convert(String),
    #[error("cannot typeset formula: {0}")]
    Typeset(String),
    #[error("malformed SVG output")]
    Svg,
}

/// Virtual files the renderer serves (path relative to the formula's directory).
fn embedded_file(path: &str) -> Option<&'static str> {
    Some(match path {
        "specs/mod.typ" => include_str!("../assets/mitex-specs/mod.typ"),
        "specs/prelude.typ" => include_str!("../assets/mitex-specs/prelude.typ"),
        "specs/latex/standard.typ" => include_str!("../assets/mitex-specs/latex/standard.typ"),
        _ => return None,
    })
}

struct TexWorld {
    library: LazyHash<typst::Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: FileId,
    source: Source,
}

impl World for TexWorld {
    fn library(&self) -> &LazyHash<typst::Library> {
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
        match embedded_file(id.vpath().get_without_slash()) {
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

static LIBRARY: LazyLock<LazyHash<typst::Library>> =
    LazyLock::new(|| LazyHash::new(typst::Library::builder().build()));

static FONTS: LazyLock<(LazyHash<FontBook>, Vec<Font>)> = LazyLock::new(|| {
    let mut book = FontBook::new();
    let mut fonts = Vec::new();
    for data in typst_assets::fonts() {
        let font = match Font::new(Bytes::new(data), 0) {
            Some(f) => f,
            None => continue,
        };
        book.push(font.info().clone());
        fonts.push(font);
    }
    (LazyHash::new(book), fonts)
});

static CACHE: LazyLock<Mutex<HashMap<u64, Formula>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Compile one formula. Results are cached by (source, display, font size).
pub fn render(latex: &str, display: bool, font_size: f32) -> Result<Formula, TexError> {
    let latex = latex.trim();
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (latex, display, font_size.to_bits()).hash(&mut h);
        h.finish()
    };
    if let Some(hit) = CACHE.lock().unwrap().get(&key) {
        return Ok(hit.clone());
    }
    let formula = compile(latex, display, font_size)?;
    CACHE.lock().unwrap().insert(key, formula.clone());
    Ok(formula)
}

/// Render a raw Typst source (used by tests to try layout variants).
pub fn render_source(source: &str) -> Result<Formula, TexError> {
    let main = FileId::new(RootedPath::new(VirtualRoot::Project, VirtualPath::new("formula.typ").expect("valid path")));
    let world = TexWorld {
        library: LIBRARY.clone(),
        book: FONTS.0.clone(),
        fonts: FONTS.1.clone(),
        main,
        source: Source::new(main, source.to_string()),
    };
    let document = match typst::compile::<typst_layout::PagedDocument>(&world).output {
        Ok(doc) => doc,
        Err(errors) => {
            let message = errors.iter().map(|e| e.message.to_string()).collect::<Vec<_>>().join("; ");
            return Err(TexError::Typeset(message));
        }
    };
    let page = document.pages().first().ok_or(TexError::Typeset("no pages".into()))?;
    let svg = typst_svg::svg(page, &typst_svg::SvgOptions { pretty: false, ..Default::default() });
    let (width, height) = svg_size(&svg).ok_or(TexError::Svg)?;
    Ok(Formula { svg: svg.into_bytes().into(), width, height })
}

fn compile(latex: &str, display: bool, font_size: f32) -> Result<Formula, TexError> {
    let math = mitex::convert_math(latex, Some(mitex_spec_gen::DEFAULT_SPEC.clone())).map_err(TexError::Convert)?;
    let math = typst_string_literal(&math);
    let _ = display; // inline and display formulas differ only in the GUI, not in Typst:
    let source_text = format!(
        "#import \"specs/mod.typ\": mitex-scope\n\
         #set page(width: auto, height: auto, margin: 1pt, fill: none)\n\
         #set text(size: {font_size}pt, fill: black)\n\
         #set math.equation(numbering: none)\n\
         #math.equation(block: true, eval(\"$\" + \"{math}\" + \"$\", scope: mitex-scope))\n"
    );
    let main = FileId::new(RootedPath::new(VirtualRoot::Project, VirtualPath::new("formula.typ").expect("valid path")));
    let world = TexWorld {
        library: LIBRARY.clone(),
        book: FONTS.0.clone(),
        fonts: FONTS.1.clone(),
        main,
        source: Source::new(main, source_text),
    };
    let document = match typst::compile::<typst_layout::PagedDocument>(&world).output {
        Ok(doc) => doc,
        Err(errors) => {
            let message = errors.iter().map(|e| e.message.to_string()).collect::<Vec<_>>().join("; ");
            return Err(TexError::Typeset(message));
        }
    };
    let page = document.pages().first().ok_or(TexError::Typeset("no pages".into()))?;
    let svg = typst_svg::svg(page, &typst_svg::SvgOptions { pretty: false, ..Default::default() });
    let (width, height) = svg_size(&svg).ok_or(TexError::Svg)?;
    Ok(Formula { svg: svg.into_bytes().into(), width, height })
}

/// Quote converted Typst code as a Typst string literal (only `\\`, `\"` and newlines need it).
fn typst_string_literal(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + 2);
    for ch in code.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Read the intrinsic `width`/`height` (in pt, treated as px) of an SVG document.
fn svg_size(svg: &str) -> Option<(f32, f32)> {
    fn attr(tag: &str, name: &str) -> Option<f32> {
        let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
        let rest = &tag[start..];
        let end = rest.find('"')?;
        let value = rest[..end].trim();
        let number: String = value.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
        let n: f32 = number.parse().ok()?;
        Some(if value.ends_with("mm") { n * 96.0 / 25.4 } else if value.ends_with("in") { n * 96.0 } else { n })
    }
    let open = svg.find("<svg")?;
    let tag = &svg[open..svg[open..].find('>')? + open];
    Some((attr(tag, "width")?, attr(tag, "height")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_fraction_to_sized_svg() {
        let f = render(r"\frac{a}{b} + \sqrt{x^2+1}", false, 16.0).unwrap();
        assert!(f.width > 10.0 && f.height > 8.0, "{:?}", (f.width, f.height));
        let text = String::from_utf8(f.svg.to_vec()).unwrap();
        assert!(text.contains("<svg"));
        assert!(text.contains("<path") || text.contains("<use"));
    }

    #[test]
    fn broken_latex_reports_error() {
        assert!(render(r"\frac{", false, 16.0).is_err());
    }
}
