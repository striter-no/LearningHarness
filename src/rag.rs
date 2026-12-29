//! Local knowledge base: lexical (BM25-style) search over everything the learner has
//! already studied — session transcripts, attached PDF extracts and saved web pages.
//!
//! This is what lets a new session lean on earlier ones ("meta-subject" links): the
//! topic text is matched against the indexed chunks and the best snippets are offered
//! to the model as prior context. Everything runs on-device; no embeddings or network.

use crate::store::Record;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One retrievable fragment.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Where it came from, e.g. `Сессия: Векторы` or `PDF: linear-algebra.pdf`.
    pub source: String,
    pub text: String,
    /// Score (higher = better); only for ordering.
    pub score: f32,
}

const STOPWORDS: &[&str] = &[
    "и", "в", "во", "не", "на", "я", "бы", "он", "с", "со", "как", "а", "то", "все", "она", "так", "его", "но", "да",
    "ты", "к", "у", "же", "вы", "за", "бы", "по", "только", "ее", "мне", "было", "вот", "от", "меня", "еще", "нет",
    "о", "из", "ему", "теперь", "когда", "даже", "ну", "вдруг", "ли", "если", "уже", "или", "ни", "быть", "был",
    "the", "a", "an", "and", "or", "of", "to", "in", "is", "are", "was", "were", "be", "been", "for", "on", "with",
    "that", "this", "it", "as", "at", "by", "from", "but", "not", "have", "has", "had", "you", "we", "they", "he",
    "she", "will", "would", "can", "could", "should", "about", "into", "than", "then", "there", "their", "which",
];

/// Lowercase alphanumeric tokens (Latin and Cyrillic), stop words removed.
pub fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 1 && !STOPWORDS.contains(t))
        .map(str::to_string)
        .collect()
}

/// A chunk of a document, pre-tokenised.
struct Doc {
    source: String,
    tokens: Vec<String>,
    text: String,
}

/// Split text into overlapping chunks of roughly `max_chars`.
pub fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let chars: Vec<char> = text.chars().collect();
    while start < chars.len() {
        let mut end = (start + max_chars).min(chars.len());
        if end < chars.len() {
            // Prefer breaking at a sentence or space boundary near the end.
            let window = &chars[start..end];
            let cut = window
                .iter()
                .rposition(|&c| c == '.' || c == '!' || c == '?' || c == '\n')
                .filter(|&p| p > max_chars / 2)
                .unwrap_or_else(|| window.iter().rposition(|&c| c == ' ').unwrap_or(max_chars - 1));
            end = start + cut + 1;
        }
        let chunk: String = chars[start..end].iter().collect();
        let trimmed = chunk.trim();
        if !trimmed.is_empty() {
            chunks.push(trimmed.to_string());
        }
        if end >= chars.len() {
            break;
        }
        start = end.saturating_sub(max_chars / 8); // small overlap
    }
    chunks
}

struct Index {
    docs: Vec<Doc>,
    /// document frequency per token
    df: HashMap<String, usize>,
}

impl Index {
    fn build(sources: Vec<(String, String)>) -> Index {
        let mut docs = Vec::new();
        let mut df: HashMap<String, usize> = HashMap::new();
        for (source, text) in sources {
            for chunk in chunk_text(&text, 900) {
                let tokens = tokenize(&chunk);
                if tokens.is_empty() {
                    continue;
                }
                let mut seen = std::collections::HashSet::new();
                for token in &tokens {
                    if seen.insert(token.clone()) {
                        *df.entry(token.clone()).or_default() += 1;
                    }
                }
                docs.push(Doc { source: source.clone(), tokens, text: chunk });
            }
        }
        Index { docs, df }
    }

    fn search(&self, query: &str, k: usize) -> Vec<Hit> {
        let query_tokens = tokenize(query);
        if query_tokens.is_empty() || self.docs.is_empty() {
            return Vec::new();
        }
        let n = self.docs.len() as f32;
        let avg_len = self.docs.iter().map(|d| d.tokens.len() as f32).sum::<f32>() / n.max(1.0);
        let (k1, b) = (1.2_f32, 0.75_f32);
        let mut hits: Vec<Hit> = self
            .docs
            .iter()
            .map(|doc| {
                let len = doc.tokens.len() as f32;
                let mut score = 0.0_f32;
                for token in &query_tokens {
                    let tf = doc.tokens.iter().filter(|t| *t == token).count() as f32;
                    if tf == 0.0 {
                        continue;
                    }
                    let df = *self.df.get(token).unwrap_or(&1) as f32;
                    let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
                    score += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * len / avg_len.max(1.0)));
                }
                Hit { source: doc.source.clone(), text: doc.text.clone(), score }
            })
            .filter(|h| h.score > 0.0)
            .collect();
        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(k);
        hits
    }
}

/// Collect the text of one session: the topic title plus the meaningful turns.
fn session_text(dir: &Path) -> Option<(String, String)> {
    let records: Vec<Record> = crate::store::Store::load(dir).ok()?;
    let state = crate::store::derive(&records);
    if state.title.is_empty() {
        return None;
    }
    let mut text = String::new();
    for item in &state.items {
        match item {
            crate::store::Item::UserText(t) | crate::store::Item::AssistantText(t) => {
                text.push_str(t);
                text.push('\n');
            }
            crate::store::Item::Question(card) => {
                if let Ok(args) = crate::agent::tools::QuestionArgs::parse(&card.call.arguments, None) {
                    text.push_str(&args.question);
                    text.push('\n');
                }
            }
            _ => {}
        }
    }
    (!text.trim().is_empty()).then_some((state.title, text))
}

/// Sources of a single session: attached PDF extracts and saved web pages.
fn session_sources(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for sub in ["sources", "research"] {
        let path = dir.join(sub);
        let Ok(entries) = std::fs::read_dir(&path) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("txt") && p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&p) {
                if !text.trim().is_empty() {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("source").to_string();
                    let label = if sub == "sources" { format!("PDF: {name}") } else { format!("Web: {name}") };
                    out.push((label, text));
                }
            }
        }
    }
    out
}

/// Search the current session's own material (attached PDFs, saved pages, transcript).
pub fn search_local(dir: &Path, query: &str, k: usize) -> Vec<Hit> {
    let mut sources = session_sources(dir);
    if let Some((title, text)) = session_text(dir) {
        sources.push((format!("Сессия: {title}"), text));
    }
    Index::build(sources).search(query, k)
}

/// Search every other session plus their material (the cross-session knowledge base).
pub fn search_knowledge(current_dir: Option<&Path>, query: &str, k: usize) -> Vec<Hit> {
    let root = crate::config::sessions_dir();
    let mut sources: Vec<(String, String)> = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    // Most recently modified first, so the freshest knowledge wins ties.
    dirs.sort_by_key(|p| std::cmp::Reverse(p.join("transcript.jsonl").metadata().and_then(|m| m.modified()).map(|t| t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)).unwrap_or(0)));
    for dir in dirs.iter().take(200) {
        if Some(dir.as_path()) == current_dir {
            continue;
        }
        if let Some((title, text)) = session_text(dir) {
            sources.push((format!("Сессия: {title}"), text));
        }
        sources.extend(session_sources(dir));
    }
    // Wiki articles are part of the learner's knowledge base too.
    if let Ok(entries) = std::fs::read_dir(crate::wiki::wiki_dir()) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if stem.starts_with('.') {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                if !text.trim().is_empty() {
                    let title = crate::wiki::title_from_markdown(&text, &stem.replace('_', " "));
                    sources.push((format!("Wiki: {title}"), text));
                }
            }
        }
    }
    Index::build(sources).search(query, k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_break_on_boundaries() {
        let text = "Alpha beta gamma. ".repeat(60);
        let chunks = chunk_text(&text, 200);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.chars().count() <= 220));
        for c in &chunks {
            assert!(!c.trim().is_empty());
        }
    }

    #[test]
    fn ranking_prefers_matching_documents() {
        let sources = vec![
            ("A".into(), "Vector spaces are defined over fields. A vector space is closed under addition.".into()),
            ("B".into(), "Fourier series decompose periodic functions into sines and cosines.".into()),
            ("C".into(), "The eigenvector equation Av = lambda v defines eigenvectors of a linear operator; eigenvectors and eigenvalues.".into()),
        ];
        let index = Index::build(sources);
        let hits = index.search("eigenvectors eigenvalues", 3);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].source, "C", "the eigenvector document must rank first");
        let fourier = index.search("fourier sines", 2);
        assert_eq!(fourier[0].source, "B");
    }

    #[test]
    fn tokenizer_drops_stopwords_and_case() {
        let tokens = tokenize("The Eigenvectors и векторы of a Matrix");
        assert!(tokens.contains(&"eigenvectors".to_string()));
        assert!(tokens.contains(&"векторы".to_string()));
        assert!(!tokens.iter().any(|t| t == "the" || t == "и" || t == "of"));
    }
}
