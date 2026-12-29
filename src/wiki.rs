//! Wiki mode: storage for generated articles and the article-writing agent.

use crate::config::{Config, Role};
use crate::llm::LlmClient;
use crate::store::{ApiFunction, ApiMessage, ApiToolCall};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;

/// Hard safety limit for one wiki turn. A soft research budget below forces the
/// model to stop researching and write/upgrade the article from gathered material.
const MAX_WIKI_STEPS: u32 = 100;
/// Tool-call budgets before we switch to "wrap up and write now".
const RESEARCH_TOOL_BUDGET: u32 = 36;
const CLARIFY_TOOL_BUDGET: u32 = 12;
pub const TOOL_UPDATE_ARTICLE: &str = "update_article";

/// Optional progress sink: receives human-readable status lines while the agent works.
pub type WikiProgress = std::sync::Arc<dyn Fn(String) + Send + Sync>;

fn report(progress: Option<&WikiProgress>, message: impl Into<String>) {
    if let Some(progress) = progress {
        progress(message.into());
    }
}

pub fn wiki_dir() -> PathBuf {
    crate::config::app_dir().join("wiki")
}

pub fn figures_dir() -> PathBuf {
    wiki_dir().join("figures")
}

fn chats_dir() -> PathBuf {
    wiki_dir().join(".chats")
}

#[derive(Clone, Debug)]
pub struct WikiArticle {
    pub slug: String,
    pub title: String,
    pub content: String,
    pub updated: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct WikiSummary {
    pub slug: String,
    pub title: String,
    pub updated: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WikiChatMessage {
    pub role: String,
    pub text: String,
}

pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for ch in title.trim().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            sep = false;
        } else if !out.is_empty() && !sep {
            out.push('_');
            sep = true;
        }
        if out.chars().count() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() { "Статья".into() } else { trimmed }
}

pub fn unique_slug(base: &str) -> String {
    let base = slug(base);
    if !wiki_dir().join(format!("{base}.md")).exists() {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}_{n}");
        if !wiki_dir().join(format!("{candidate}.md")).exists() {
            return candidate;
        }
        n += 1;
    }
}

pub fn title_from_markdown(content: &str, fallback: &str) -> String {
    for line in content.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("# ") {
            let title = rest.trim().trim_matches('#').trim();
            if !title.is_empty() {
                return title.to_string();
            }
        }
    }
    fallback.trim().chars().take(80).collect()
}

pub fn article_path(slug: &str) -> PathBuf {
    wiki_dir().join(format!("{slug}.md"))
}

pub fn load_article(slug: &str) -> Option<WikiArticle> {
    let path = article_path(slug);
    let content = std::fs::read_to_string(&path).ok()?;
    let updated = path
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .map(DateTime::<Utc>::from)
        .unwrap_or_else(Utc::now);
    let title = title_from_markdown(&content, &slug.replace('_', " "));
    Some(WikiArticle { slug: slug.to_string(), title, content, updated })
}

pub fn save_article(slug: &str, content: &str) -> Result<WikiArticle, String> {
    let dir = wiki_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create wiki dir: {e}"))?;
    let path = article_path(slug);
    std::fs::write(&path, content.as_bytes()).map_err(|e| format!("cannot save article: {e}"))?;
    let title = title_from_markdown(content, &slug.replace('_', " "));
    Ok(WikiArticle { slug: slug.to_string(), title, content: content.to_string(), updated: Utc::now() })
}

pub fn list_articles() -> Vec<WikiSummary> {
    let dir = wiki_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if stem.starts_with('.') {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else { continue };
        let updated = path
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .map(DateTime::<Utc>::from)
            .unwrap_or_else(Utc::now);
        out.push(WikiSummary {
            slug: stem.to_string(),
            title: title_from_markdown(&content, &stem.replace('_', " ")),
            updated,
        });
    }
    out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.title.cmp(&b.title)));
    out
}

pub fn delete_article(slug: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(article_path(slug));
    let _ = std::fs::remove_file(chat_path(slug));
    let _ = std::fs::remove_file(wiki_dir().join(format!("{slug}.pdf")));
    Ok(())
}

fn chat_path(slug: &str) -> PathBuf {
    chats_dir().join(format!("{slug}.jsonl"))
}

pub fn load_chat(slug: &str) -> Vec<WikiChatMessage> {
    let Ok(text) = std::fs::read_to_string(chat_path(slug)) else { return Vec::new() };
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

pub fn save_chat(slug: &str, messages: &[WikiChatMessage]) -> Result<(), String> {
    std::fs::create_dir_all(chats_dir()).map_err(|e| format!("cannot create chat dir: {e}"))?;
    let mut text = String::new();
    for message in messages {
        text.push_str(&serde_json::to_string(message).map_err(|e| e.to_string())?);
        text.push('\n');
    }
    std::fs::write(chat_path(slug), text).map_err(|e| format!("cannot save chat: {e}"))
}

fn language_name(code: &str) -> &'static str {
    match code {
        "en" => "English",
        "ru" => "Russian",
        "de" => "German",
        "es" => "Spanish",
        "fr" => "French",
        _ => "the learner's language",
    }
}

fn wiki_tools(include_update: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": crate::agent::tools::TOOL_WEB_SEARCH,
            "description": "Search the web. Returns up to 8 results with title, url and a snippet. Use it to ground facts and find good sources.",
            "parameters": {"type": "object", "required": ["query"], "properties": {
                "query": {"type": "string"}
            }}
        }),
        json!({
            "name": crate::agent::tools::TOOL_READ_PAGE,
            "description": "Fetch a web page and return its readable text (also reads PDF links).",
            "parameters": {"type": "object", "required": ["url"], "properties": {
                "url": {"type": "string"}
            }}
        }),
        json!({
            "name": crate::agent::tools::TOOL_SEARCH_KNOWLEDGE,
            "description": "Search the learner's entire knowledge base: all study sessions, attached PDFs and saved pages. Use it to connect the article to what the learner has already studied.",
            "parameters": {"type": "object", "required": ["query"], "properties": {
                "query": {"type": "string"}
            }}
        }),
        json!({
            "name": crate::agent::tools::TOOL_SVG_DIAGRAM,
            "description": "Create a clean, readable monochrome diagram for the article. PREFER the structured `diagram` field: the tool wraps text and sizes/spaces every box itself so text never overlaps. Layouts: `steps`/`flow_vertical` (steps: [{title,text}]), `flow_horizontal`, `layers` (layers: [{title,text}]), `columns`/`comparison` (columns: [{title,items:[strings]}]). Use `svg` only for custom mathematical/geometric drawings. The figure is rendered as a monochrome alpha mask: use stroke-only boxes (fill='none', stroke='black', stroke-width='1.5'), never filled backgrounds behind text; font-family='Inter, Arial, sans-serif', font-size >= 15, font-weight 400 (500 for headings), never bold; generous spacing, no overlapping text; no scripts/external images; width/height <= 800.",
            "parameters": {"type": "object", "required": ["title"], "properties": {
                "title": {"type": "string"},
                "caption": {"type": "string"},
                "diagram": {
                    "type": "object",
                    "description": "Structured diagram (preferred): {layout: 'steps'|'flow_vertical'|'flow_horizontal'|'layers'|'columns'|'comparison', steps: [{title,text}], layers: [{title,text}], columns: [{title,text,items}]}",
                    "properties": {
                        "layout": {"type": "string"},
                        "steps": {"type": "array"},
                        "layers": {"type": "array"},
                        "columns": {"type": "array"}
                    }
                },
                "svg": {"type": "string", "description": "Raw SVG only for custom drawings, following the readability rules."}
            }}
        }),
    ];
    if include_update {
        tools.push(json!({
            "name": TOOL_UPDATE_ARTICLE,
            "description": "Replace the current article with the full updated Markdown after integrating the learner's clarification. Pass the complete article (including the title and all unchanged sections).",
            "parameters": {"type": "object", "required": ["content"], "properties": {
                "content": {"type": "string", "description": "Complete updated article in Markdown."}
            }}
        }));
    }
    tools
}

fn system_prompt(cfg: &Config, clarification: bool) -> String {
    let lang = language_name(&cfg.language);
    let mut prompt = format!(
        "You are the author of the Learning Harness Wiki — a personal, reliable knowledge base. Write in {lang}. Write in Markdown (LaTeX: $...$ inline, $$...$$ display). You have tools: `web_search` and `read_page` for research, `search_knowledge` to see what the learner has already studied in earlier sessions, and `svg_diagram` for diagrams.\n\n"
    );
    if clarification {
        prompt.push_str(
            "The learner is clarifying a point in an existing article. Use the conversation, research tools if needed, and update the article so the explanation is integrated where it belongs: call `update_article` with the COMPLETE updated Markdown article (keep the # title and all existing sections; add or expand the relevant explanation, example, or a new subsection). After updating, reply briefly to the learner about what was added. Keep the article structure clean and don't duplicate the same explanation in two places.\n",
        );
    } else {
        prompt.push_str(
            "Write a complete, well-structured, self-contained article answering the learner's request at the requested level. Do real research first: use `web_search` (and `read_page` on promising hits) to verify facts and collect sources, and use `search_knowledge` to build on the learner's existing knowledge where relevant. Then write the final article as Markdown:\n- start with a single `# Title` heading;\n- use `##` and `###` sections, short paragraphs, concrete examples, formulas in LaTeX, tables and code when useful;\n- when a diagram or scheme makes an explanation clearer, call `svg_diagram` and include the returned image reference verbatim; prefer its structured `diagram` layouts (steps/layers/columns) so text never overlaps, keep labels short, fonts regular (not bold) >=15px, stroke-only boxes and generous spacing;\n- cite sources inline as [title](url) when a claim depends on them.\nDo not mention your tools or research process in the article. Keep the level of detail matching the requested level. When research is done, output the complete article as your final response (no extra wrapper).\n",
        );
    }
    prompt
}

fn prior_knowledge_block(query: &str) -> String {
    let hits = crate::rag::search_knowledge(None, query, 5);
    if hits.is_empty() {
        return String::new();
    }
    let mut out = String::from("Relevant material the learner has already studied (use it to connect the article to their knowledge, do not blindly repeat it):\n");
    for hit in hits {
        out.push_str(&format!("---\n[{}]\n{}\n", hit.source, hit.text.chars().take(900).collect::<String>()));
    }
    out.push('\n');
    out
}

#[derive(Clone, Debug)]
pub struct WikiRunResult {
    /// The complete article Markdown (new or updated).
    pub content: String,
    /// A short reply for the clarification chat (empty for the initial generation).
    pub reply: String,
    pub updated: bool,
}

fn strip_wrapping_fence(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("```") && trimmed.ends_with("```") && trimmed.lines().count() > 2 {
        let inner = trimmed.trim_start_matches("```");
        let inner = inner.split_once('\n').map(|(_, rest)| rest).unwrap_or(inner);
        return inner.trim_end_matches("```").trim().to_string();
    }
    trimmed.to_string()
}

fn clean_article(text: &str, fallback_title: &str) -> String {
    let mut content = strip_wrapping_fence(text);
    if content.trim().is_empty() {
        content = format!("# {fallback_title}\n");
    }
    content
}

fn prepare_attachments(paths: &[PathBuf]) -> (String, Vec<String>) {
    use base64::Engine as _;
    let mut text = String::new();
    let mut images = Vec::new();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => match std::fs::read(path) {
                Ok(bytes) => {
                    let mime = match ext.as_str() {
                        "jpg" | "jpeg" => "image/jpeg",
                        "gif" => "image/gif",
                        "webp" => "image/webp",
                        "bmp" => "image/bmp",
                        _ => "image/png",
                    };
                    images.push(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes)));
                }
                Err(e) => text.push_str(&format!("[не удалось прочитать изображение {name}: {e}]\n")),
            },
            "pdf" => match crate::pdfread::extract_text(path) {
                Ok(content) => {
                    let content: String = content.chars().take(12_000).collect();
                    text.push_str(&format!("--- Файл: {name} ---\n{content}\n\n"));
                }
                Err(e) => text.push_str(&format!("[не удалось прочитать PDF {name}: {e}]\n")),
            },
            "txt" | "md" | "markdown" | "rs" | "py" | "js" | "ts" | "json" | "toml" | "yaml" | "yml" | "csv" | "html" | "htm" | "xml" | "tex" | "bib" | "c" | "h" | "cpp" | "hpp" | "java" | "go" | "sh" => {
                match std::fs::read_to_string(path) {
                    Ok(content) => {
                        let content: String = content.chars().take(12_000).collect();
                        text.push_str(&format!("--- Файл: {name} ---\n{content}\n\n"));
                    }
                    Err(e) => text.push_str(&format!("[не удалось прочитать файл {name}: {e}]\n")),
                }
            }
            _ => text.push_str(&format!("[вложение {name}: неподдерживаемый тип файла]\n")),
        }
    }
    if !text.is_empty() {
        text = format!("The learner attached these files to the request (use them when relevant):\n{text}\n");
    }
    (text, images)
}

async fn run_agent(cfg: &Config, user_prompt: String, current_article: Option<String>, include_update: bool, images: Vec<String>, progress: Option<WikiProgress>) -> Result<WikiRunResult, String> {
    let (provider, model) = cfg
        .model_for(Role::Tutor)
        .ok_or_else(|| crate::lang::tr("Модель не настроена: добавьте провайдера в настройках."))?;
    let client = LlmClient::new(provider, &model.id).map_err(|e| e.to_string())?;
    let tools = wiki_tools(include_update);
    let mut user_message = ApiMessage::user(user_prompt);
    user_message.images = images;
    let mut messages = vec![
        ApiMessage {
            role: "system".into(),
            content: Some(system_prompt(cfg, include_update)),
            tool_calls: vec![],
            tool_call_id: None,
            name: None,
            attachments: vec![],
            images: vec![],
        },
        user_message,
    ];
    let mut article = current_article.unwrap_or_default();
    let mut updated = false;
    let http = crate::research::http_client();
    let research_budget = if include_update { CLARIFY_TOOL_BUDGET } else { RESEARCH_TOOL_BUDGET };
    let mut research_calls = 0u32;
    let mut wrap_up = false;
    for step in 0..MAX_WIKI_STEPS {
        if research_calls >= research_budget && !wrap_up {
            wrap_up = true;
            let wrap_message = if include_update {
                "Research budget is exhausted. Do not search the web or read more pages. Use what you already have to update the article (call update_article with the complete updated Markdown, or just reply if no change is needed), then give a short reply to the learner."
            } else {
                "Research budget is exhausted. Do not search the web or read more pages. Write the complete final Markdown article NOW using the material you already have. You may briefly note what is uncertain; the learner can ask follow-up questions later to refine the article."
            };
            messages.push(ApiMessage::user(wrap_message));
            report(progress.as_ref(), crate::lang::tr("Собираю статью из найденных материалов…"));
        }
        let stage = if wrap_up {
            if include_update {
                crate::lang::tr("Формулирую пояснение к статье…")
            } else {
                crate::lang::tr("Собираю статью из найденных материалов…")
            }
        } else if include_update {
            if step == 0 {
                crate::lang::tr("Обдумываю уточнение…")
            } else {
                crate::lang::tr("Формулирую пояснение к статье…")
            }
        } else if step == 0 {
            crate::lang::tr("Составляю план исследования…")
        } else {
            crate::lang::tr("Осмысливаю материалы и пишу статью…")
        };
        report(progress.as_ref(), stage);
        // Once the research budget is spent, hide research tools from the model so
        // it has to finish the article instead of looping forever.
        let active_tools: Vec<Value> = if wrap_up {
            tools
                .iter()
                .filter(|tool| {
                    matches!(
                        tool.get("name").and_then(|v| v.as_str()),
                        Some(crate::agent::tools::TOOL_SVG_DIAGRAM) | Some(TOOL_UPDATE_ARTICLE)
                    )
                })
                .cloned()
                .collect()
        } else {
            tools.clone()
        };
        let response = client.chat_stream(&messages, &active_tools, |_| {}).await.map_err(|e| e.to_string())?;
        let text = response.text.trim().to_string();
        let calls = response.tool_calls;
        if calls.is_empty() {
            if !include_update {
                let content = clean_article(&text, "");
                return Ok(WikiRunResult { content, reply: String::new(), updated: true });
            }
            // Clarification: ensure the explanation is actually added to the article.
            if !updated {
                if !article.trim().is_empty() {
                    article.push_str("\n\n");
                }
                article.push_str("## Пояснение\n\n");
                if !text.is_empty() {
                    article.push_str(&text);
                } else {
                    article.push_str("_(Модель не добавила пояснение.)_");
                }
                article.push('\n');
                updated = true;
            }
            return Ok(WikiRunResult { content: article, reply: text, updated });
        }
        let api_calls: Vec<ApiToolCall> = calls
            .iter()
            .map(|c| ApiToolCall {
                id: c.id.clone(),
                kind: "function".into(),
                function: ApiFunction { name: c.name.clone(), arguments: c.arguments.to_string() },
            })
            .collect();
        messages.push(ApiMessage {
            role: "assistant".into(),
            content: (!text.is_empty()).then(|| text.clone()),
            tool_calls: api_calls,
            tool_call_id: None,
            name: None,
            attachments: vec![],
            images: vec![],
        });
        for call in calls {
            let result = match call.name.as_str() {
                crate::agent::tools::TOOL_WEB_SEARCH => {
                    let query = call.arguments.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
                    if research_calls >= research_budget {
                        json!({ "error": "research budget exhausted: do not search anymore; write/finish the article now with what you have" })
                    } else {
                        research_calls += 1;
                        report(progress.as_ref(), crate::lang::trf("Ищу в интернете: {}", &[&query]));
                        match crate::research::web_search(query, &http).await {
                            Ok(hits) => json!({ "results": hits.iter().map(|h| json!({"title": h.title, "url": h.url, "snippet": h.snippet})).collect::<Vec<_>>() }),
                            Err(e) => json!({ "error": e }),
                        }
                    }
                }
                crate::agent::tools::TOOL_READ_PAGE => {
                    let url = call.arguments.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
                    if research_calls >= research_budget {
                        json!({ "error": "research budget exhausted: do not read more pages; write/finish the article now with what you have" })
                    } else {
                        research_calls += 1;
                        report(progress.as_ref(), crate::lang::trf("Читаю страницу: {}", &[&url]));
                        match crate::research::read_page(url, &http).await {
                            Ok(page) => json!({ "title": page.title, "url": page.url, "text": page.text }),
                            Err(e) => json!({ "error": e }),
                        }
                    }
                }
                crate::agent::tools::TOOL_SEARCH_KNOWLEDGE => {
                    let query = call.arguments.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
                    if research_calls >= research_budget {
                        json!({ "error": "research budget exhausted: do not search the knowledge base anymore; write/finish the article now with what you have" })
                    } else {
                        research_calls += 1;
                        report(progress.as_ref(), crate::lang::trf("Ищу в изученных материалах: {}", &[&query]));
                        let hits = crate::rag::search_knowledge(None, query, 6);
                        json!({ "results": hits.iter().map(|h| json!({"source": h.source, "text": h.text})).collect::<Vec<_>>() })
                    }
                }
                crate::agent::tools::TOOL_SVG_DIAGRAM => {
                    match (|| -> Result<Value, String> {
                        let title = call.arguments.get("title").and_then(|v| v.as_str()).unwrap_or("diagram").trim().to_string();
                        report(progress.as_ref(), crate::lang::trf("Рисую схему: {}", &[&title]));
                        let (svg, _, _) = crate::svg::diagram_from_args(&call.arguments)?;
                        let name = crate::svg::save_svg(&figures_dir(), &title, &svg)?;
                        let caption = call.arguments.get("caption").and_then(|v| v.as_str()).unwrap_or("").trim();
                        let alt = if caption.is_empty() { title } else { caption.to_string() };
                        Ok(json!({
                            "ok": true,
                            "file": name,
                            "markdown": format!("![{}](figure:{})", alt.replace('[', "(").replace(']', ")"), name)
                        }))
                    })() {
                        Ok(v) => v,
                        Err(e) => json!({ "error": e }),
                    }
                }
                TOOL_UPDATE_ARTICLE => match {
                    report(progress.as_ref(), crate::lang::tr("Обновляю статью…"));
                    call.arguments.get("content").and_then(|v| v.as_str())
                } {
                    None => json!({ "error": "missing `content`" }),
                    Some(content) => {
                        let content = clean_article(content, "");
                        if content.trim().is_empty() {
                            json!({ "error": "`content` must not be empty" })
                        } else {
                            article = content;
                            updated = true;
                            json!({ "ok": true })
                        }
                    }
                },
                other => json!({ "error": format!("unknown tool `{other}`") }),
            };
            messages.push(ApiMessage::tool_result(call.id, result.to_string()));
        }
    }
    Err("wiki agent did not finish the article in time".into())
}

/// Generate a new article for a learner's request, optionally with attached files.
pub async fn generate_article(cfg: &Config, query: &str, attachments: &[PathBuf], progress: Option<WikiProgress>) -> Result<WikiRunResult, String> {
    let query = query.trim();
    if query.is_empty() && attachments.is_empty() {
        return Err("the wiki request must not be empty".into());
    }
    let (attached, images) = prepare_attachments(attachments);
    let request = if query.is_empty() {
        "The learner attached files and asks for a wiki article based on them."
    } else {
        query
    };
    let prior = prior_knowledge_block(request);
    let prompt = format!(
        "Learner's request for a wiki article:\n{request}\n\n{attached}{prior}Research the topic and write the article now."
    );
    run_agent(cfg, prompt, None, false, images, progress).await
}

/// Clarify a point in an existing article; the explanation is added to the article.
pub async fn clarify_article(cfg: &Config, article: &str, history: &[WikiChatMessage], question: &str, attachments: &[PathBuf], progress: Option<WikiProgress>) -> Result<WikiRunResult, String> {
    let question = question.trim();
    if question.is_empty() && attachments.is_empty() {
        return Err("the question must not be empty".into());
    }
    let (attached, images) = prepare_attachments(attachments);
    let request = if question.is_empty() {
        "The learner attached files to clarify the article."
    } else {
        question
    };
    let prior = prior_knowledge_block(request);
    let mut conversation = String::new();
    for msg in history.iter().rev().take(8).rev() {
        conversation.push_str(&format!("{}: {}\n", msg.role, msg.text));
    }
    let prompt = format!(
        "Current article (complete Markdown):\n<article>\n{article}\n</article>\n\nRecent conversation about the article:\n{conversation}\nNew comment/question from the learner:\n{request}\n\n{attached}{prior}Clarify this in the article: call `update_article` with the complete updated Markdown article (integrate the explanation into the right section), then reply briefly to the learner."
    );
    run_agent(cfg, prompt, Some(article.to_string()), true, images, progress).await
}

/// Export an article to `<wiki_dir>/<slug>.pdf` using the bundled Typst engine.
pub fn export_article_pdf(slug: &str) -> Result<PathBuf, String> {
    let article = load_article(slug).ok_or("article not found")?;
    crate::doc_export::export_markdown_to_pdf(&article.content, &figures_dir(), &wiki_dir().join(format!("{slug}.pdf")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_slug() {
        assert_eq!(title_from_markdown("# Векторные пространства\n\ntext", "fallback"), "Векторные пространства");
        assert_eq!(slug("Векторные пространства: основы!"), "Векторные_пространства_основы");
    }

    #[test]
    fn strips_markdown_fence_wrapper() {
        assert_eq!(strip_wrapping_fence("```markdown\n# T\n\ntext\n```"), "# T\n\ntext");
    }

    #[test]
    fn prepares_text_and_image_attachments() {
        let dir = std::env::temp_dir().join(format!("lh-wiki-attach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, "Полезная заметка про векторы").unwrap();
        let png = dir.join("pic.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nfake").unwrap();
        let (text, images) = prepare_attachments(&[txt, png]);
        assert!(text.contains("Полезная заметка про векторы"));
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with("data:image/png;base64,"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_lists_and_loads_articles_and_chat() {
        let _guard = crate::TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("lh-wiki-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        let slug = unique_slug("Векторы: основы");
        assert_eq!(slug, "Векторы_основы");
        save_article(&slug, "# Векторы\n\nСтатья.").unwrap();
        let slug2 = unique_slug("Векторы: основы");
        assert_eq!(slug2, "Векторы_основы_2");
        let list = list_articles();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Векторы");
        let article = load_article(&slug).unwrap();
        assert!(article.content.contains("Статья."));
        let chat = vec![WikiChatMessage { role: "user".into(), text: "Почему?".into() }];
        save_chat(&slug, &chat).unwrap();
        assert_eq!(load_chat(&slug), chat);
        let _ = std::fs::remove_dir_all(&home);
    }
}
