//! The research agent: web search and page reading for the tutor.
//!
//! Search uses Firecrawl's keyless MCP endpoint (the same approach OpenCode uses),
//! with DuckDuckGo's HTML endpoints as a fallback. Pages are fetched once, reduced to
//! readable text and cached under `~/.learningharness/cache/web` so repeated lookups
//! during a session stay fast and polite. Everything that touches the network is
//! async; the parsers are pure and unit-tested.

use futures::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageText {
    pub title: String,
    pub url: String,
    pub text: String,
}

/// A polite client for fetching web pages (used for both search and reading).
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .timeout(std::time::Duration::from_secs(45))
        .user_agent("Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36 learningharness/0.1")
        .build()
        .expect("reqwest client")
}

static SEARCH_CACHE: Mutex<Option<HashMap<String, Vec<SearchResult>>>> = Mutex::new(None);

/// Search the web. Results are memoised per query for the app's lifetime.
pub async fn web_search(query: &str, http: &reqwest::Client) -> Result<Vec<SearchResult>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    {
        let guard = SEARCH_CACHE.lock().map_err(|_| "search cache poisoned")?;
        if let Some(hits) = guard.as_ref().and_then(|m| m.get(query)) {
            return Ok(hits.clone());
        }
    }
    let hits = web_search_uncached(query, http).await?;
    if let Ok(mut guard) = SEARCH_CACHE.lock() {
        guard.get_or_insert_with(HashMap::new).insert(query.to_string(), hits.clone());
    }
    Ok(hits)
}

async fn web_search_uncached(query: &str, http: &reqwest::Client) -> Result<Vec<SearchResult>, String> {
    let mut errors = Vec::new();
    match tokio::time::timeout(Duration::from_secs(15), firecrawl_search(query, http)).await {
        Ok(Ok(hits)) if !hits.is_empty() => return Ok(hits),
        Ok(Ok(_)) => errors.push("Firecrawl returned no results".to_string()),
        Ok(Err(e)) => errors.push(format!("Firecrawl: {e}")),
        Err(_) => errors.push("Firecrawl: timed out".to_string()),
    }
    match duckduckgo_search(query, http).await {
        Ok(hits) if !hits.is_empty() => return Ok(hits),
        Ok(_) => errors.push("DuckDuckGo returned no results".to_string()),
        Err(e) => errors.push(format!("DuckDuckGo: {e}")),
    }
    Err(format!("web search failed: {}", errors.join("; ")))
}

/// Keyless Firecrawl MCP search (the same provider OpenCode falls back to when no
/// API key is configured). The endpoint answers with an SSE stream that stays open
/// after the result event, so we stop as soon as the JSON-RPC response arrives.
async fn firecrawl_search(query: &str, http: &reqwest::Client) -> Result<Vec<SearchResult>, String> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "firecrawl_search",
            "arguments": { "query": query, "limit": 3 }
        }
    });
    let response = http
        .post("https://mcp.firecrawl.dev/v2/mcp")
        .header("Accept", "application/json, text/event-stream")
        .header("User-Agent", "opencode/1.0")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(format!("HTTP {}: {}", status.as_u16(), truncate_chars(text.trim(), 200)));
    }
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("response failed: {e}"))?;
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        while let Some((end, sep_len)) = find_sse_event_end(&buffer) {
            let block = buffer[..end].to_string();
            buffer.drain(..end + sep_len);
            let data: String = block
                .lines()
                .filter_map(|line| line.trim_end_matches('\r').strip_prefix("data:"))
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n");
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else { continue };
            if let Some(err) = value.get("error") {
                return Err(format!("search error: {}", error_text(err)));
            }
            if let Some(result) = value.get("result") {
                if result.get("isError").and_then(|v| v.as_bool()) == Some(true) {
                    return Err(format!("search error: {}", error_text(result)));
                }
                return parse_firecrawl_result(result);
            }
        }
    }
    Err("search returned no response".into())
}

fn find_sse_event_end(buffer: &str) -> Option<(usize, usize)> {
    let a = buffer.find("\n\n").map(|i| (i, 2));
    let b = buffer.find("\r\n\r\n").map(|i| (i, 4));
    match (a, b) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

fn error_text(value: &serde_json::Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    if let Some(message) = value.get("message").and_then(|v| v.as_str()) {
        return message.to_string();
    }
    if let Some(content) = value.get("content").and_then(|v| v.as_array()) {
        let text: Vec<&str> = content.iter().filter_map(|item| item.get("text").and_then(|t| t.as_str())).collect();
        if !text.is_empty() {
            return truncate_chars(&text.join(" "), 300);
        }
    }
    truncate_chars(&value.to_string(), 300)
}

fn parse_firecrawl_result(result: &serde_json::Value) -> Result<Vec<SearchResult>, String> {
    let text = result
        .get("content")
        .and_then(|v| v.as_array())
        .and_then(|items| items.iter().find_map(|item| item.get("text").and_then(|t| t.as_str())))
        .ok_or("search returned no content")?;
    let payload: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("bad search payload: {e}"))?;
    if payload.get("success").and_then(|v| v.as_bool()) == Some(false) {
        let message = payload
            .get("error")
            .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(|v| v.as_str())))
            .unwrap_or("search failed");
        return Err(message.to_string());
    }
    let items = payload
        .pointer("/data/web")
        .and_then(|v| v.as_array())
        .or_else(|| payload.get("web").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items {
        let Some(url) = item.get("url").and_then(|v| v.as_str()).map(str::trim).filter(|u| !u.is_empty()) else { continue };
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let snippet = item
            .get("description")
            .or_else(|| item.get("snippet"))
            .or_else(|| item.get("content"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        out.push(SearchResult {
            title: if title.is_empty() { url.to_string() } else { title },
            url: url.to_string(),
            snippet: truncate_chars(snippet.trim(), 600),
        });
        if out.len() >= 8 {
            break;
        }
    }
    Ok(out)
}

async fn duckduckgo_search(query: &str, http: &reqwest::Client) -> Result<Vec<SearchResult>, String> {
    let url = format!("https://html.duckduckgo.com/html/?q={}", urlencode(query));
    let response = http
        .get(&url)
        .header("Accept-Language", "en,ru;q=0.8")
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = response.status();
    let html = response.text().await.map_err(|e| format!("response failed: {e}"))?;
    if html.contains("anomaly-modal") || html.contains("challenge-form") || !status.is_success() {
        return Err(format!("HTTP {} (blocked by a bot challenge)", status.as_u16()));
    }
    let mut hits = parse_search_results(&html);
    if hits.is_empty() {
        // Some regions redirect the html endpoint to lite; try it once.
        let lite = format!("https://lite.duckduckgo.com/lite/?q={}", urlencode(query));
        if let Ok(response) = http.get(&lite).send().await {
            let status = response.status();
            if let Ok(html) = response.text().await {
                if html.contains("anomaly-modal") || html.contains("challenge-form") || !status.is_success() {
                    return Err(format!("HTTP {} (blocked by a bot challenge)", status.as_u16()));
                }
                hits = parse_search_results(&html);
            }
        }
    }
    hits.truncate(8);
    Ok(hits)
}

/// Does the URL point at a PDF (by extension, ignoring the query string)?
fn url_is_pdf(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".pdf")
}

/// Fetch a page and reduce it to readable text (cached on disk per URL).
/// PDF links are downloaded and parsed with the local extractor, so the research
/// agent can read papers and handouts found on the web.
pub async fn read_page(url: &str, http: &reqwest::Client) -> Result<PageText, String> {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("only http(s) URLs are supported".into());
    }
    let cache_path = cache_file(url);
    if let Some(page) = read_cache(&cache_path, url) {
        return Ok(page);
    }
    let response = http
        .get(url)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let bytes = response.bytes().await.map_err(|e| format!("response failed: {e}"))?;
    let page = if content_type.contains("pdf") || url_is_pdf(url) {
        let text = crate::pdfread::extract_text_from_mem(&bytes)?;
        PageText { title: url.to_string(), url: url.to_string(), text: truncate_chars(&text, 10_000) }
    } else if content_type.contains("json") {
        PageText { title: url.to_string(), url: url.to_string(), text: truncate_chars(&String::from_utf8_lossy(&bytes), 8_000) }
    } else {
        let html = String::from_utf8_lossy(&bytes);
        let title = extract_title(&html).unwrap_or_else(|| url.to_string());
        PageText { title, url: url.to_string(), text: truncate_chars(&html_to_text(&html), 8_000) }
    };
    write_cache(&cache_path, &page);
    Ok(page)
}

// -- disk cache -------------------------------------------------------------

fn cache_file(url: &str) -> PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    crate::config::app_dir().join("cache").join("web").join(format!("{:016x}.md", hasher.finish()))
}

fn read_cache(path: &std::path::Path, url: &str) -> Option<PageText> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut lines = raw.splitn(3, '\n');
    let title = lines.next()?.strip_prefix("# ")?.to_string();
    let source = lines.next()?.strip_prefix("url: ")?.to_string();
    let text = lines.next()?.to_string();
    let _ = url;
    Some(PageText { title, url: source, text })
}

fn write_cache(path: &std::path::Path, page: &PageText) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format!("# {}\nurl: {}\n{}", page.title, page.url, page.text));
}

// -- pure HTML helpers ------------------------------------------------------

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for byte in s.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*byte as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Minimal HTML entity decoding for the entities that appear in search snippets.
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let end = rest.find(';');
        let candidate_end = end.unwrap_or(rest.len()).min(pos + 12);
        let entity = &rest[..=candidate_end.min(rest.len() - 1)];
        let replaced = match entity {
            "&amp;" => Some('&'),
            "&lt;" => Some('<'),
            "&gt;" => Some('>'),
            "&quot;" => Some('"'),
            "&#x27;" | "&#39;" => Some('\''),
            "&nbsp;" => Some(' '),
            _ => None,
        };
        match (replaced, end) {
            (Some(ch), Some(_)) => {
                out.push(ch);
                rest = &rest[entity.len()..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// DuckDuckGo wraps outbound links in `//duckduckgo.com/l/?uddg=<encoded>`; unwrap them.
fn unwrap_ddg_url(href: &str) -> String {
    let href = decode_entities(href);
    if let Some(pos) = href.find("uddg=") {
        let tail = &href[pos + 5..];
        let encoded = tail.split('&').next().unwrap_or(tail);
        let mut decoded = String::new();
        let mut chars = encoded.bytes();
        while let Some(b) = chars.next() {
            match b {
                b'+' => decoded.push(' '),
                b'%' => match (chars.next(), chars.next()) {
                    (Some(hi), Some(lo)) => {
                        let hex = format!("{}{}", hi as char, lo as char);
                        if let Ok(v) = u8::from_str_radix(&hex, 16) {
                            decoded.push(v as char);
                        }
                    }
                    _ => {}
                },
                _ => decoded.push(b as char),
            }
        }
        // Only accept http(s) targets.
        if decoded.starts_with("http://") || decoded.starts_with("https://") {
            return decoded;
        }
    }
    href
}

fn attr_value(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let pos = tag.find(&needle)?;
    let rest = &tag[pos + needle.len()..];
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let end = rest[1..].find(quote)? + 1;
        Some(rest[1..end].to_string())
    } else {
        let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Extract `<a>` tags whose class contains `class_fragment`.
fn anchors_with_class(html: &str, class_fragment: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let end = rest[start..].find('>').map(|i| start + i).unwrap_or(rest.len());
        let tag = &rest[start..=end.min(rest.len() - 1)];
        if tag.len() >= 2 && tag[..2].eq_ignore_ascii_case("<a") {
            let classes = attr_value(tag, "class").unwrap_or_default();
            if classes.contains(class_fragment) {
                let href = attr_value(tag, "href").unwrap_or_default();
                // Inner text: up to the closing </a>.
                let after = &rest[end + 1..];
                let close = after.find("</a>").unwrap_or(0);
                let text = html_to_text(&after[..close]);
                out.push((href, text));
            }
        }
        rest = &rest[end + 1..];
    }
    out
}

/// Pull search results out of a DuckDuckGo HTML/lite results page.
pub fn parse_search_results(html: &str) -> Vec<SearchResult> {
    let mut links = anchors_with_class(html, "result__a");
    if links.is_empty() {
        links = anchors_with_class(html, "result-link");
    }
    let snippets = anchors_with_class(html, "result__snippet");
    if snippets.is_empty() {
        // lite pages put snippets in <td class="result-snippet">, not anchors
    }
    let td_snippets = snippets_from_td(html);
    let mut out = Vec::new();
    for (i, (href, text)) in links.iter().enumerate() {
        let url = unwrap_ddg_url(href);
        if !url.starts_with("http") {
            continue;
        }
        let title = text.trim().to_string();
        if title.is_empty() {
            continue;
        }
        let snippet = snippets
            .get(i)
            .map(|(_, s)| s.trim().to_string())
            .or_else(|| td_snippets.get(i).cloned())
            .unwrap_or_default();
        out.push(SearchResult { title, url, snippet });
    }
    out
}

fn snippets_from_td(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<td") {
        let end = rest[start..].find('>').map(|i| start + i).unwrap_or(rest.len());
        let tag = &rest[start..=end.min(rest.len() - 1)];
        let classes = attr_value(tag, "class").unwrap_or_default();
        let after = &rest[end + 1..];
        let close = after.find("</td>").unwrap_or(0);
        if classes.contains("result-snippet") || classes.contains("result__snippet") {
            out.push(html_to_text(&after[..close]).trim().to_string());
        }
        rest = &after[close..];
    }
    out
}

fn extract_title(html: &str) -> Option<String> {
    let start = html.find("<title")?;
    let open_end = html[start..].find('>')? + start;
    let close = html[open_end..].find("</title>")? + open_end;
    let title = html_to_text(&html[open_end + 1..close]).trim().to_string();
    (!title.is_empty()).then_some(title)
}

/// Very small readability: drop script/style/head blocks, strip tags (block tags and
/// `<br>` become whitespace), decode entities and collapse runs of whitespace.
pub fn html_to_text(html: &str) -> String {
    const SKIP: [&str; 5] = ["script", "style", "noscript", "svg", "head"];
    let mut text = String::with_capacity(html.len() / 2);
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&collapse_inline(&rest[..start]));
        rest = &rest[start..];
        let open_tag_end = rest.find('>').map(|i| i + 1).unwrap_or(rest.len());
        let tag = &rest[..open_tag_end];
        let name: String = tag[1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if SKIP.contains(&name.as_str()) {
            // Skip to the matching closing tag (or the end when unclosed).
            let close = format!("</{name}");
            match find_ci(rest, &close) {
                Some(pos) => rest = &rest[pos..],
                None => break,
            }
            continue;
        }
        let space = matches!(name.as_str(), "p" | "div" | "br" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "table" | "section" | "article" | "blockquote" | "pre" | "ul" | "ol");
        if space {
            text.push(' ');
        }
        if name == "td" || name == "th" {
            text.push(' ');
        }
        rest = &rest[open_tag_end..];
    }
    text.push_str(&collapse_inline(rest));
    // Collapse the whitespace runs introduced by block tags.
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out.trim().to_string()
}

/// Decode entities in a text fragment without touching tags (used for text between tags).
fn collapse_inline(s: &str) -> String {
    decode_entities(s)
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let ned = needle.as_bytes();
    if ned.is_empty() || hay.len() < ned.len() {
        return None;
    }
    (0..=hay.len() - ned.len()).find(|&i| hay[i..i + ned.len()].eq_ignore_ascii_case(ned))
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r##"
<html><body>
<div class="results">
<div class="result results_links">
<h2 class="result__title">
<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fen.wikipedia.org%2Fwiki%2FEigenvector%2Frut&amp;rut=1">Eigenvalues &amp; eigenvectors — Wikipedia</a>
</h2>
<a class="result__snippet" href="#">The eigenvector of a linear transformation is a non-zero vector that changes only by a scalar factor.</a>
</div>
<div class="result">
<h2><a class="result__a" href="https://mathworld.com/eigen">Eigenvalue -- from Wolfram MathWorld</a></h2>
<a class="result__snippet" href="#">In linear algebra, an eigenvalue of a matrix is a scalar &lambda; such that Av = &lambda;v.</a>
</div>
</div>
</body></html>
"##;

    #[test]
    fn parses_ddg_html_results() {
        let hits = parse_search_results(FIXTURE);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Eigenvalues & eigenvectors — Wikipedia");
        assert_eq!(hits[0].url, "https://en.wikipedia.org/wiki/Eigenvector/rut");
        assert!(hits[0].snippet.contains("non-zero vector"));
        assert_eq!(hits[1].url, "https://mathworld.com/eigen");
        assert!(hits[1].snippet.contains("Av"));
    }

    #[test]
    fn parses_lite_results() {
        let lite = r#"
<table>
<tr><td><a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Fx" class="result-link">Example &amp; Co</a></td></tr>
<tr><td class="result-snippet">A &lt;useful&gt; snippet with &#39;quotes&#39;.</td></tr>
</table>"#;
        let hits = parse_search_results(lite);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Example & Co");
        assert_eq!(hits[0].url, "https://example.org/x");
        assert_eq!(hits[0].snippet, "A <useful> snippet with 'quotes'.");
    }

    #[test]
    fn page_text_extraction() {
        let html = r#"<html><head><title>Proj &amp; Dot</title><style>.x{color:red}</style></head>
<body><script>var x = 1;</script><h1>Hello</h1><p>First  paragraph.</p><!-- c --><p>Second.</p></body></html>"#;
        assert_eq!(extract_title(html).as_deref(), Some("Proj & Dot"));
        let text = html_to_text(html);
        assert!(text.contains("Hello"));
        assert!(text.contains("First paragraph."));
        assert!(text.contains("Second."));
        assert!(!text.contains("var x"), "script bodies are dropped");
        assert!(!text.contains("color:red"), "style bodies are dropped");
    }

    #[test]
    fn pdf_urls_are_detected() {
        assert!(url_is_pdf("https://arxiv.org/pdf/2401.00001.pdf"));
        assert!(url_is_pdf("http://x.example/paper.PDF?download=1"));
        assert!(!url_is_pdf("https://en.wikipedia.org/wiki/Pdf"));
        assert!(!url_is_pdf("https://x.example/paper.pdf.txt"));
    }

    #[test]
    fn entity_decoding() {
        assert_eq!(decode_entities("a &amp; b &lt;c&gt; &#x27;q&#x27; &nbsp;&mdash;"), "a & b <c> 'q'  &mdash;");
        assert_eq!(decode_entities("no entities"), "no entities");
        assert_eq!(decode_entities("standalone & then ;"), "standalone & then ;");
    }

    #[test]
    fn parses_firecrawl_mcp_result() {
        let payload = serde_json::json!({
            "success": true,
            "data": { "web": [
                {"url": "https://example.org/a", "title": "Example A", "description": "First\n result"},
                {"url": "https://example.org/b", "title": "", "description": "Second"}
            ]}
        });
        let result = serde_json::json!({
            "content": [{ "type": "text", "text": payload.to_string() }]
        });
        let hits = parse_firecrawl_result(&result).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Example A");
        assert_eq!(hits[0].url, "https://example.org/a");
        assert_eq!(hits[0].snippet, "First result");
        assert_eq!(hits[1].title, "https://example.org/b");
        let failed = serde_json::json!({"content": [{"text": "{\"success\":false,\"error\":\"daily limit\"}"}]});
        assert!(parse_firecrawl_result(&failed).unwrap_err().contains("daily limit"));
    }

    #[test]
    fn finds_sse_event_boundaries() {
        assert_eq!(find_sse_event_end("event: message\ndata: {}\n\nnext"), Some((23, 2)));
        assert_eq!(find_sse_event_end("event: message\r\ndata: {}\r\n\r\n"), Some((24, 4)));
        assert_eq!(find_sse_event_end("partial"), None);
    }
}
