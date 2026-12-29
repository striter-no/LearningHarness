//! Tool definitions exposed to the model (JSON schemas) and argument parsing.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const TOOL_ASK_QUESTION: &str = "ask_question";
pub const TOOL_UPDATE_PLAN: &str = "update_plan";
pub const TOOL_COMPLETE_NODE: &str = "complete_node";
pub const TOOL_SUBMIT_LADDERS: &str = "submit_ladders";
pub const TOOL_PROBE_VERDICT: &str = "probe_verdict";
pub const TOOL_EXAM_START: &str = "start_exam";
pub const TOOL_EXAM_REPORT: &str = "exam_report";
pub const TOOL_WEB_SEARCH: &str = "web_search";
pub const TOOL_READ_PAGE: &str = "read_page";
pub const TOOL_SEARCH_SOURCES: &str = "search_sources";
pub const TOOL_SEARCH_KNOWLEDGE: &str = "search_knowledge";
pub const TOOL_SVG_DIAGRAM: &str = "svg_diagram";

/// Tools whose execution hits the network or the disk index: they are executed
/// asynchronously by the caller (see `Engine::complete_calls`).
pub fn is_async_tool(name: &str) -> bool {
    matches!(name, TOOL_WEB_SEARCH | TOOL_READ_PAGE | TOOL_SEARCH_SOURCES | TOOL_SEARCH_KNOWLEDGE)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Free research chat: the learner is still deciding where to start.
    Explore,
    #[default]
    Probe,
    Plan,
    Teach,
    Practice,
    Exam,
    Done,
}

/// Tool schemas for a phase.
pub fn tools_for(phase: Phase) -> Vec<Value> {
    let ask = json!({
        "name": TOOL_ASK_QUESTION,
        "description": "Ask the learner a question and wait for their answer. The learner sees the question, writes an answer and their reasoning (and a confidence rating when ask_confidence is true). Your turn ends until they answer.",
        "parameters": {
            "type": "object",
            "required": ["question", "kind", "purpose"],
            "properties": {
                "question": {"type": "string", "description": "The question in Markdown. LaTeX: $...$ inline, $$...$$ display. Never include the correct answer. Never ask the learner to rate confidence in the question text; when ask_confidence is true the app shows a slider automatically."},
                "kind": {"type": "string", "enum": ["free_text", "choice"], "description": "free_text: the learner writes an answer. choice: pick from options."},
                "options": {"type": "array", "items": {"type": "string"}, "minItems": 2, "maxItems": 6, "description": "For kind=choice: the answer options (2-6), unprefixed."},
                "correct_answer": {"description": "kind=choice: array of 0-based option indices that are correct. kind=free_text: a model answer you grade against. Required unless purpose is clarify.", "oneOf": [{"type": "array", "items": {"type": "integer"}}, {"type": "string"}]},
                "explanation": {"type": "string", "description": "Optional short explanation shown after answering (not in exams)."},
                "ask_confidence": {"type": "boolean", "description": "Show a confidence slider (0-100%). Use true when a confident wrong answer would reveal a misconception."},
                "purpose": {"type": "string", "enum": ["clarify", "probe", "predict", "check", "exam", "practice"]},
                "node_id": {"type": "string", "description": "Plan node the question relates to (predict/check/exam)."},
                "strand": {"type": "string", "description": "Probe only: the strand name exactly as instructed."},
                "level": {"type": "integer", "description": "Probe only: the ladder level index exactly as instructed."}
            }
        }
    });
    let update_plan = json!({
        "name": TOOL_UPDATE_PLAN,
        "description": "Create or replace the learning plan: a dependency tree of nodes from the learner's current knowledge to the goal.",
        "parameters": {
            "type": "object",
            "required": ["nodes"],
            "properties": {
                "nodes": {"type": "array", "minItems": 1, "items": {"type": "object", "required": ["id", "title"], "properties": {
                    "id": {"type": "string", "description": "Short slug [a-z0-9_-], stable across updates."},
                    "title": {"type": "string"},
                    "summary": {"type": "string", "description": "One line: what the learner will hold after this node."}
                }}},
                "edges": {"type": "array", "items": {"type": "object", "required": ["from", "to"], "properties": {"from": {"type": "string"}, "to": {"type": "string"}}, "description": "from = prerequisite node id, to = dependent node id."}}
            }
        }
    });
    let complete = json!({
        "name": TOOL_COMPLETE_NODE,
        "description": "Mark a plan node as completed (the learner holds it) or as needing review.",
        "parameters": {"type": "object", "required": ["node_id"], "properties": {
            "node_id": {"type": "string"},
            "status": {"type": "string", "enum": ["done", "needs_review"], "description": "Default done."}
        }}
    });
    let ladders = json!({
        "name": TOOL_SUBMIT_LADDERS,
        "description": "Submit the prerequisite strands and, for each, an ordered ladder of difficulty levels the app will binary-search with your questions.",
        "parameters": {"type": "object", "required": ["ladders"], "properties": {
            "ladders": {"type": "array", "minItems": 1, "maxItems": 6, "items": {"type": "object", "required": ["strand", "levels"], "properties": {
                "strand": {"type": "string", "description": "Name of the prerequisite strand."},
                "levels": {"type": "array", "minItems": 3, "maxItems": 10, "items": {"type": "string"}, "description": "Concrete descriptions from simplest to most advanced."}
            }}}
        }}
    });
    let verdict = json!({
        "name": TOOL_PROBE_VERDICT,
        "description": "Record whether the learner demonstrated the probed level. Call exactly once after each probe answer.",
        "parameters": {"type": "object", "required": ["passed"], "properties": {
            "passed": {"type": "boolean"},
            "note": {"type": "string", "description": "One sentence: what the reasoning showed."}
        }}
    });
    let exam_start = json!({
        "name": TOOL_EXAM_START,
        "description": "Begin the exam: declare how many questions you will ask.",
        "parameters": {"type": "object", "required": ["count"], "properties": {"count": {"type": "integer"}}}
    });
    let exam_report = json!({
        "name": TOOL_EXAM_REPORT,
        "description": "Finish the exam: verdicts for every question in the order asked, plus a summary.",
        "parameters": {"type": "object", "required": ["questions", "summary"], "properties": {
            "questions": {"type": "array", "items": {"type": "object", "required": ["passed", "comment"], "properties": {
                "passed": {"type": "boolean"},
                "comment": {"type": "string", "description": "What was right or wrong, and the correct idea."}
            }}},
            "summary": {"type": "string", "description": "Overall result and what to review."}
        }}
    });
    let web_search = json!({
        "name": TOOL_WEB_SEARCH,
        "description": "Search the web. Returns up to 8 results with title, url and a snippet. Use it to ground the plan in real curricula, articles and terminology, and to look up precise facts while teaching.",
        "parameters": {"type": "object", "required": ["query"], "properties": {
            "query": {"type": "string", "description": "Search query (the language of the expected results works best)."}
        }}
    });
    let read_page = json!({
        "name": TOOL_READ_PAGE,
        "description": "Fetch a web page and return its readable text (cached after the first read). Also reads PDF links: papers and handouts are parsed locally into text. Use after web_search when a snippet is not enough.",
        "parameters": {"type": "object", "required": ["url"], "properties": {
            "url": {"type": "string", "description": "Full http(s) URL (an HTML page or a PDF document)."}
        }}
    });
    let search_sources = json!({
        "name": TOOL_SEARCH_SOURCES,
        "description": "Search the learner's own material in this session: attached PDFs, saved web pages and this conversation. Returns the most relevant fragments.",
        "parameters": {"type": "object", "required": ["query"], "properties": {
            "query": {"type": "string", "description": "What to look for."}
        }}
    });
    let search_knowledge = json!({
        "name": TOOL_SEARCH_KNOWLEDGE,
        "description": "Search the learner's entire knowledge base: all earlier sessions, their attached PDFs and saved pages. Use it to connect the current topic to what the learner has already studied.",
        "parameters": {"type": "object", "required": ["query"], "properties": {
            "query": {"type": "string", "description": "What to look for."}
        }}
    });
    let svg_diagram = json!({
        "name": TOOL_SVG_DIAGRAM,
        "description": "Create a clean, readable monochrome diagram to explain a scheme, process, layers, comparison or concept. PREFER the structured `diagram` field: the tool itself measures/wraps text, sizes every box and spaces arrows/columns, so text never overlaps. Layouts: `steps`/`flow_vertical` (steps: [{title,text}]), `flow_horizontal` (steps in a row), `layers` (layers: [{title,text}]), `columns`/`comparison` (columns: [{title,items:[strings]}]). Keep labels concise. Only use `svg` for custom mathematical/geometric drawings. The figure is rendered as a monochrome alpha mask (no colors): draw boxes with fill='none' stroke='black' stroke-width='1.5'; never use filled boxes/backgrounds behind text; font-family='Inter, Arial, sans-serif', font-size >= 15, font-weight 400 (or 500 for headings), never bold; keep generous spacing so text never touches shapes, arrows or other text; no scripts/external images/HTML; viewBox width/height <= 800 (or up to 1500 for horizontal flow). The tool saves the figure and returns a markdown image reference; include that markdown verbatim where the figure belongs.",
        "parameters": {"type": "object", "required": ["title"], "properties": {
            "title": {"type": "string", "description": "Short figure title, also used as the file name."},
            "caption": {"type": "string", "description": "Optional caption shown under the figure."},
            "diagram": {
                "type": "object",
                "description": "Structured diagram (preferred). Required layout: 'steps'|'flow_vertical'|'flow_horizontal'|'layers'|'columns'|'comparison'. Examples: {\"layout\":\"steps\",\"steps\":[{\"title\":\"Вход\",\"text\":\"сигнал приходит в дендрит\"},{\"title\":\"Сома\",\"text\":\"суммирование потенциалов\"}]}; {\"layout\":\"layers\",\"layers\":[{\"title\":\"Слой 1\",\"text\":\"...\"}]}; {\"layout\":\"columns\",\"columns\":[{\"title\":\"Тип A\",\"items\":[\"свойство 1\",\"свойство 2\"]}]}",
                "properties": {
                    "layout": {"type": "string", "enum": ["steps", "flow_vertical", "flow_horizontal", "layers", "columns", "comparison"]},
                    "steps": {"type": "array", "items": {"type": "object", "properties": {"title": {"type": "string"}, "text": {"type": "string"}}}},
                    "layers": {"type": "array", "items": {"type": "object", "properties": {"title": {"type": "string"}, "text": {"type": "string"}}}},
                    "columns": {"type": "array", "items": {"type": "object", "properties": {"title": {"type": "string"}, "text": {"type": "string"}, "items": {"type": "array", "items": {"type": "string"}}}}}
                }
            },
            "svg": {"type": "string", "description": "Raw complete SVG markup for custom drawings. Only if structured `diagram` cannot express the figure. Must follow the readability rules above (sparse stroke-only boxes, fonts >=15px, weight 400/500, no bold, no overlapping text)."}
        }}
    });
    let research = vec![web_search, read_page, search_sources, search_knowledge];
    match phase {
        Phase::Explore => {
            let mut tools = research;
            tools.push(ask);
            tools
        }
        Phase::Probe => vec![ladders, ask, verdict],
        Phase::Plan => {
            let mut tools = research;
            tools.push(update_plan);
            tools
        }
        Phase::Teach => {
            let mut tools = vec![ask.clone(), complete, update_plan, svg_diagram];
            tools.extend(research);
            tools
        }
        Phase::Practice => {
            let mut tools = vec![ask, svg_diagram];
            tools.extend(research);
            tools
        }
        Phase::Exam => vec![exam_start, ask, exam_report],
        Phase::Done => {
            let mut tools = vec![ask, svg_diagram];
            tools.extend(research);
            tools
        }
    }
}

/// Parsed `ask_question` arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionArgs {
    pub question: String,
    pub kind: QuestionKind,
    pub options: Vec<String>,
    pub correct: CorrectAnswer,
    pub explanation: String,
    pub ask_confidence: bool,
    pub purpose: Purpose,
    pub node_id: Option<String>,
    pub strand: Option<String>,
    pub level: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionKind {
    FreeText,
    Choice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CorrectAnswer {
    /// 0-based option indices.
    Choice(Vec<usize>),
    Model(String),
    /// Clarifying questions have no answer key.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Clarify,
    Probe,
    Predict,
    Check,
    Exam,
    Practice,
}

impl QuestionArgs {
    /// Parse and normalise; `target` overrides strand/level for probe questions.
    pub fn parse(args: &Value, target: Option<(String, usize)>) -> Result<QuestionArgs, String> {
        let mut question = args.get("question").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if question.is_empty() {
            return Err("`question` must not be empty".into());
        }
        let ask_confidence = args.get("ask_confidence").and_then(|v| v.as_bool()).unwrap_or(false);
        if ask_confidence {
            question = strip_confidence_requests(&question);
        }
        let purpose = match args.get("purpose").and_then(|v| v.as_str()) {
            Some("clarify") => Purpose::Clarify,
            Some("probe") => Purpose::Probe,
            Some("predict") => Purpose::Predict,
            Some("check") => Purpose::Check,
            Some("exam") => Purpose::Exam,
            Some("practice") => Purpose::Practice,
            _ => return Err("`purpose` must be one of clarify, probe, predict, check, exam, practice".into()),
        };
        let options: Vec<String> = args
            .get("options")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|o| o.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        let kind = if args.get("kind").and_then(|v| v.as_str()) == Some("choice") && options.len() >= 2 {
            QuestionKind::Choice
        } else {
            QuestionKind::FreeText
        };
        let correct = match (kind, args.get("correct_answer")) {
            (QuestionKind::Choice, Some(Value::Array(a))) => CorrectAnswer::Choice(a.iter().filter_map(|v| v.as_u64()).map(|v| v as usize).filter(|i| *i < options.len()).collect()),
            (_, Some(Value::String(s))) if !s.trim().is_empty() => CorrectAnswer::Model(s.trim().to_string()),
            _ => CorrectAnswer::None,
        };
        if purpose != Purpose::Clarify && matches!(correct, CorrectAnswer::None) {
            return Err("`correct_answer` is required unless purpose is clarify".into());
        }
        if matches!(correct, CorrectAnswer::Choice(ref v) if v.is_empty()) {
            return Err("`correct_answer` must reference at least one valid option index".into());
        }
        let (strand, level) = match target {
            Some((s, l)) => (Some(s), Some(l)),
            None => (args.get("strand").and_then(|v| v.as_str()).map(str::to_string), args.get("level").and_then(|v| v.as_u64()).map(|v| v as usize)),
        };
        Ok(QuestionArgs {
            question,
            kind,
            options,
            correct,
            explanation: args.get("explanation").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            ask_confidence,
            purpose,
            node_id: args.get("node_id").and_then(|v| v.as_str()).map(str::to_string),
            strand,
            level,
        })
    }

    pub fn correct_choice(&self) -> Option<Vec<usize>> {
        match &self.correct {
            CorrectAnswer::Choice(v) => Some(v.clone()),
            _ => None,
        }
    }
}

/// Drop parenthetical requests like "(Поставь уверенность.)" from a question when the
/// app already shows the confidence slider.
fn strip_confidence_requests(text: &str) -> String {
    let mentions_confidence = |s: &str| {
        let lower = s.to_lowercase();
        lower.contains("уверен") || lower.contains("confidence") || lower.contains("how sure")
    };
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(start) = rest.find('(') {
        let Some(rel_end) = rest[start..].find(')') else { break };
        let end = start + rel_end;
        let inside = &rest[start + 1..end];
        out.push_str(&rest[..start]);
        if mentions_confidence(inside) {
            changed = true;
            let kept: Vec<&str> = inside.split(';').map(str::trim).filter(|part| !part.is_empty() && !mentions_confidence(part)).collect();
            if !kept.is_empty() {
                out.push('(');
                out.push_str(&kept.join("; "));
                out.push(')');
            }
        } else {
            out.push_str(&rest[start..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    if !changed {
        return text.trim().to_string();
    }
    out.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_choice_question_and_overrides_probe_target() {
        let args = json!({"question": " Q? ", "kind": "choice", "options": ["a", "b", "c"], "correct_answer": [1], "purpose": "probe", "ask_confidence": true, "strand": "wrong", "level": 9});
        let q = QuestionArgs::parse(&args, Some(("S".into(), 2))).unwrap();
        assert_eq!(q.kind, QuestionKind::Choice);
        assert_eq!(q.correct_choice(), Some(vec![1]));
        assert_eq!((q.strand.as_deref(), q.level), (Some("S"), Some(2)));
        assert!(q.ask_confidence);
    }

    #[test]
    fn strips_confidence_requests_from_question() {
        let args = json!({
            "question": "Отметь все слова (Можно выбрать несколько; поставь уверенность.)",
            "kind": "choice",
            "options": ["a", "b"],
            "correct_answer": [0],
            "purpose": "probe",
            "ask_confidence": true
        });
        let q = QuestionArgs::parse(&args, None).unwrap();
        assert!(!q.question.to_lowercase().contains("уверен"), "got {}", q.question);
        assert!(q.question.contains("Можно выбрать несколько"), "got {}", q.question);
    }

    #[test]
    fn rejects_missing_answer_key() {
        let err = QuestionArgs::parse(&json!({"question": "Q", "kind": "free_text", "purpose": "check"}), None).unwrap_err();
        assert!(err.contains("correct_answer"));
        let ok = QuestionArgs::parse(&json!({"question": "Q", "purpose": "clarify"}), None).unwrap();
        assert_eq!(ok.purpose, Purpose::Clarify);
    }

    #[test]
    fn tools_per_phase() {
        let probe_tools = tools_for(Phase::Probe);
        let names: Vec<&str> = probe_tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec![TOOL_SUBMIT_LADDERS, TOOL_ASK_QUESTION, TOOL_PROBE_VERDICT]);
        let plan_tools = tools_for(Phase::Plan);
        let plan_names: Vec<&str> = plan_tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(plan_names.contains(&TOOL_UPDATE_PLAN));
        assert!(plan_names.contains(&TOOL_WEB_SEARCH), "planning can research");
        let teach_tools = tools_for(Phase::Teach);
        let teach_names: Vec<&str> = teach_tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(teach_names.contains(&TOOL_ASK_QUESTION) && teach_names.contains(&TOOL_READ_PAGE));
        let explore_tools = tools_for(Phase::Explore);
        let explore_names: Vec<&str> = explore_tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(explore_names.contains(&TOOL_WEB_SEARCH) && explore_names.contains(&TOOL_ASK_QUESTION));
        let practice_tools = tools_for(Phase::Practice);
        let practice_names: Vec<&str> = practice_tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(practice_names.contains(&TOOL_ASK_QUESTION) && practice_names.contains(&TOOL_WEB_SEARCH));
        assert!(!practice_names.contains(&TOOL_EXAM_REPORT));
        assert!(!tools_for(Phase::Exam).iter().any(|t| t["name"].as_str() == Some(TOOL_WEB_SEARCH)), "exams stay closed-book");
    }
}
