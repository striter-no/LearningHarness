//! The PDF reading agent: turns an attached PDF into plain text the tutor can search.
//!
//! Extraction is pure `pdf-extract` (no external tools) wrapped in `catch_unwind` —
//! a malformed file must degrade to an error message, never a crash. The text is
//! saved next to the session transcript as `sources/<name>.txt` and becomes part of
//! the session's local knowledge base (see `rag::search_local`).

use std::path::Path;

/// Extract the text of a PDF file (best effort, panic-safe).
pub fn extract_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    extract_text_from_mem(&bytes).map_err(|e| format!("failed to parse {}: {e}", path.display()))
}

/// Panic-safe wrapper around the extractor.
pub fn extract_text_from_mem(bytes: &[u8]) -> Result<String, String> {
    let bytes = bytes.to_vec();
    let result = std::panic::catch_unwind(move || pdf_extract::extract_text_from_mem(&bytes));
    match result {
        Ok(Ok(text)) => Ok(clean(&text)),
        Ok(Err(e)) => Err(format!("extraction failed: {e}")),
        Err(_) => Err("extraction failed: the PDF could not be parsed".into()),
    }
}

/// Normalise extractor output: collapse whitespace runs but keep paragraph breaks.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if ch == '\n' {
            if !last_was_space {
                out.push('\n');
            }
            last_was_space = true;
        } else if ch.is_whitespace() {
            if !last_was_space {
                out.push(' ');
            }
            last_was_space = true;
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    out.trim().to_string()
}

/// Where the extracted text of an attachment lives inside the session directory.
pub fn source_path(session_dir: &Path, original: &Path) -> std::path::PathBuf {
    let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or("source");
    let safe: String = stem.chars().take(60).filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
    let name = if safe.is_empty() { "source".to_string() } else { safe };
    let mut path = session_dir.join("sources").join(format!("{name}.txt"));
    let mut n = 2;
    while path.exists() {
        path = session_dir.join("sources").join(format!("{name}-{n}.txt"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal valid one-page PDF with a single text line.
    fn minimal_pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
        let objects = format!(
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
             2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
             3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n\
             4 0 obj\n<< /Length {len} >>\nstream\n{stream}\nendstream\nendobj\n\
             5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
            len = stream.len(),
        );
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        let mut pos = pdf.len();
        for (_i, chunk) in objects.split("endobj\n").enumerate() {
            if chunk.trim().is_empty() { continue; }
            offsets.push(pos);
            let obj = format!("{chunk}endobj\n");
            pos += obj.len();
            pdf.push_str(&obj);
        }
        let xref_pos = pdf.len();
        pdf.push_str(&format!("xref\n0 {}\n", offsets.len() + 1));
        pdf.push_str("0000000000 65535 f \n");
        for off in &offsets {
            pdf.push_str(&format!("{off:010} 00000 n \n"));
        }
        pdf.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", offsets.len() + 1));
        pdf.into_bytes()
    }

    #[test]
    fn extracts_text_from_minimal_pdf() {
        let bytes = minimal_pdf("Hello PDF");
        let text = extract_text_from_mem(&bytes).unwrap();
        assert!(text.contains("Hello"), "got: {text:?}");
    }

    #[test]
    fn rejects_garbage_gracefully() {
        assert!(extract_text_from_mem(b"not a pdf at all").is_err());
    }

    #[test]
    fn source_paths_are_unique() {
        let dir = std::env::temp_dir().join(format!("lh-pdf-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("sources"));
        let a = source_path(&dir, std::path::Path::new("/home/x/Linear Algebra.pdf"));
        std::fs::write(&a, "x").unwrap();
        let b = source_path(&dir, std::path::Path::new("/home/x/Linear Algebra.pdf"));
        assert_ne!(a, b, "the second attachment with the same name must not collide");
        assert!(a.to_string_lossy().contains("Linear"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
