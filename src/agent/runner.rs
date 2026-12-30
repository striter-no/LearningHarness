//! The session engine: appends events, replays them into state, executes tools and
//! decides what happens next. It is UI-agnostic; the GUI and the headless tests both
//! drive it through `build_request` / `apply_response`.

use crate::agent::prompts;
use crate::agent::tools::*;
use crate::config::Config;
use crate::llm::{AssistantResponse, LlmClient, LlmError};
use crate::store::{self, Answer, Event, Item, NodeStatus, Record, SessionState, Store, ApiMessage};
use serde_json::{json, Value};
use std::path::PathBuf;

/// Maximum model calls within one run (safety net against tool loops).
pub const MAX_STEPS: u32 = 24;
/// Maximum reminders per run when the model answers without calling the required tool.
pub const MAX_NUDGES: u32 = 3;

/// Facts about the state *before* a model response is applied (derive applies tool effects eagerly).
struct PreState {
    awaiting_verdict: bool,
    exam_not_started: bool,
    ladders_submitted: bool,
}

/// What the engine wants after a model response was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Call the model again (a tool was executed or an instruction was injected).
    Continue,
    /// A question is on screen; wait for the learner.
    WaitForAnswer,
    /// The model finished its turn with plain text.
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub next: Next,
    pub error: Option<String>,
    /// Research tool calls (web search, page reads, RAG) that the caller must execute
    /// asynchronously and deliver via `Engine::complete_calls`.
    pub pending_calls: Vec<ToolCall>,
}

/// A turn whose tool results are not complete yet: the async calls are still running.
struct PendingTurn {
    calls: Vec<ToolCall>,
    /// Per call, in call order: a ready result, an async slot, or no result at all
    /// (an accepted question, whose result arrives when the learner answers).
    results: Vec<Slot>,
    question_pending: bool,
}

enum Slot {
    Ready(Value),
    Async,
    Skip,
}

/// What `Engine::ingest_file` did with an attached file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ingested {
    /// A document whose text was extracted; the model reads it via `search_sources`.
    Doc { name: String, chars: usize },
    /// An image copied as-is; it is attached to the next user message for vision.
    Image { name: String },
}

pub struct Engine {
    pub dir: PathBuf,
    pub records: Vec<Record>,
    pub state: SessionState,
    pub cfg: Config,
    nudges: u32,
    phase_before_exam: Phase,
    /// Phase changes and synthetic instructions raised by a tool; appended only after every
    /// tool result of the turn, so tool results directly follow the assistant's tool calls
    /// (the ordering OpenAI-compatible endpoints require).
    deferred: Vec<Event>,
    /// The turn currently waiting on async research tools.
    pending_turn: Option<PendingTurn>,
}

impl Engine {
    pub fn create(prompt: &str, cfg: &Config) -> Result<Engine, String> {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("the topic must not be empty".into());
        }
        let title: String = prompt.lines().next().unwrap_or("").chars().take(80).collect();
        let mut store = Store::create(&title).map_err(|e| e.to_string())?;
        let dir = store.dir.clone();
        let mut engine = Engine { dir, records: Vec::new(), state: SessionState::default(), cfg: cfg.clone(), nudges: 0, phase_before_exam: Phase::Teach, deferred: Vec::new(), pending_turn: None };
        engine.append(&mut store, Event::Header { title: title.clone(), created: chrono::Utc::now() })?;
        engine.append(&mut store, Event::Phase { phase: Phase::Probe })?;
        engine.append(&mut store, Event::User { text: prompt.to_string(), synthetic: false, attachments: vec![] })?;
        engine.inject_prior_knowledge(&title)?;
        engine.append(&mut store, Event::User {
            text: format!("The learner wants to learn: {prompt}. Start the probe now: call `submit_ladders` (optionally ask one clarifying question first with purpose \"clarify\" if the goal is too vague)."),
            synthetic: true,
            attachments: vec![],
            })?;
        Ok(engine)
    }

    /// A research chat for a broad area: discuss where to start before any probing.
    /// An empty prompt is allowed — the chat opens with the model asking what to learn.
    pub fn create_exploration(prompt: &str, cfg: &Config) -> Result<Engine, String> {
        let prompt = prompt.trim();
        let title: String = if prompt.is_empty() {
            crate::lang::tr("Выбор темы")
        } else {
            prompt.lines().next().unwrap_or("").chars().take(80).collect()
        };
        let mut store = Store::create(&title).map_err(|e| e.to_string())?;
        let dir = store.dir.clone();
        let mut engine = Engine { dir, records: Vec::new(), state: SessionState::default(), cfg: cfg.clone(), nudges: 0, phase_before_exam: Phase::Teach, deferred: Vec::new(), pending_turn: None };
        engine.append(&mut store, Event::Header { title: title.clone(), created: chrono::Utc::now() })?;
        engine.append(&mut store, Event::Phase { phase: Phase::Explore })?;
        if !prompt.is_empty() {
            engine.append(&mut store, Event::User { text: prompt.to_string(), synthetic: false, attachments: vec![] })?;
        }
        engine.inject_prior_knowledge(&title)?;
        let instruction = if prompt.is_empty() {
            "The learner opened this research chat without naming a topic: they want help deciding what to learn. Ask them in one short message what area interests them and what their goal is, then wait for their reply. Do not call any tools yet.".to_string()
        } else {
            format!("The learner named a broad area and wants help choosing where to start: {prompt}. Sketch the field, research it with `web_search` if useful, ask about their goal and background, and converge on 2\u{2013}3 concrete candidate topics.")
        };
        engine.append(&mut store, Event::User { text: instruction, synthetic: true, attachments: vec![] })?;
        Ok(engine)
    }

    /// The learner pressed "Start learning": leave the explore chat for the chosen focus.
    pub fn begin_learning(&mut self, focus: &str) -> Result<(), String> {
        if self.state.phase != Phase::Explore {
            return Err("learning has already started".into());
        }
        self.nudges = 0;
        self.push(Event::Phase { phase: Phase::Probe })?;
        self.push(Event::User { text: prompts::explore_to_probe_handoff(focus), synthetic: true, attachments: vec![] })
    }

    /// Offer the model what earlier sessions already covered (the RAG knowledge base).
    fn inject_prior_knowledge(&mut self, title: &str) -> Result<(), String> {
        let hits = crate::rag::search_knowledge(Some(&self.dir), title, 3);
        if hits.is_empty() {
            return Ok(());
        }
        let block = prompts::prior_knowledge_block(
            &hits.iter().map(|h| format!("({}) {}", h.source, Self::truncate(&h.text, 900))).collect::<Vec<_>>(),
        );
        let mut store = Store::open(&self.dir).map_err(|e| e.to_string())?;
        self.append(&mut store, Event::User { text: block, synthetic: true, attachments: vec![] })
    }

    pub fn open(dir: impl Into<PathBuf>, cfg: &Config) -> Result<Engine, String> {
        let dir = dir.into();
        let records = store::Store::load(&dir).map_err(|e| e.to_string())?;
        let state = store::derive(&records);
        Ok(Engine { dir, records, state, cfg: cfg.clone(), nudges: 0, phase_before_exam: Phase::Teach, deferred: Vec::new(), pending_turn: None })
    }

    fn truncate(s: &str, max: usize) -> String {
        s.chars().take(max).collect()
    }

    fn append(&mut self, store: &mut Store, event: Event) -> Result<(), String> {
        let at = store.append(&event).map_err(|e| e.to_string())?;
        self.records.push(Record { at, event });
        self.state = store::derive(&self.records);
        store::write_markdown(&self.dir, &self.state).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Append using a fresh file handle (the engine does not keep the store open between runs).
    fn defer(&mut self, event: Event) {
        self.deferred.push(event);
    }

    pub fn push(&mut self, event: Event) -> Result<(), String> {
        let mut store = Store::open(&self.dir).map_err(|e| e.to_string())?;
        self.append(&mut store, event)
    }

    // -- conversation input -------------------------------------------------

    pub fn send_user_text(&mut self, text: &str) -> Result<(), String> {
        self.send_user_text_with(text, &[])
    }

    /// Deliver the learner's message, optionally with attached image files
    /// (names as stored in the session's `sources/` directory).
    pub fn send_user_text_with(&mut self, text: &str, attachments: &[String]) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() && attachments.is_empty() {
            return Err("empty message".into());
        }
        self.nudges = 0;
        self.push(Event::User { text: text.to_string(), synthetic: false, attachments: attachments.to_vec() })
    }

    /// Take a learner-attached file into the session: extract PDF text, copy text
    /// files and images. Returns the ingested kind plus the events to record (documents
    /// raise a `Source` event and a note for the model; images are attached to the next
    /// user message instead).
    fn prepare_ingest(&self, path: &std::path::Path) -> Result<(Ingested, Vec<Event>), String> {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        const IMAGES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
        const TEXTS: [&str; 24] = ["txt", "md", "markdown", "rs", "py", "js", "ts", "json", "toml", "yaml", "yml", "csv", "html", "htm", "xml", "tex", "bib", "c", "h", "cpp", "hpp", "java", "go", "sh"];
        if ext == "pdf" {
            let text = crate::pdfread::extract_text(path)?;
            let chars = text.chars().count();
            let out = crate::pdfread::source_path(&self.dir, path);
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&out, &text).map_err(|e| format!("failed to save the extract: {e}"))?;
            let saved = out.file_name().and_then(|n| n.to_str()).unwrap_or(&name).to_string();
            let events = vec![
                Event::Source { name: saved.clone(), chars },
                Event::User {
                    text: format!("The learner attached the PDF \"{saved}\" ({chars} characters of extracted text). Consult it with `search_sources` when it is relevant."),
                    synthetic: true,
                    attachments: vec![],
                },
            ];
            Ok((Ingested::Doc { name: saved, chars }, events))
        } else if IMAGES.contains(&ext.as_str()) {
            let bytes = std::fs::read(path).map_err(|e| format!("failed to read {name}: {e}"))?;
            let out = self.unique_source(&name, &ext);
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&out, &bytes).map_err(|e| format!("failed to save {name}: {e}"))?;
            let saved = out.file_name().and_then(|n| n.to_str()).unwrap_or(&name).to_string();
            Ok((Ingested::Image { name: saved }, Vec::new()))
        } else if TEXTS.contains(&ext.as_str()) || ext.is_empty() {
            let text = std::fs::read_to_string(path).map_err(|e| format!("failed to read {name}: {e}"))?;
            let chars = text.chars().count();
            let out = crate::pdfread::source_path(&self.dir, path);
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&out, &text).map_err(|e| format!("failed to save {name}: {e}"))?;
            let saved = out.file_name().and_then(|n| n.to_str()).unwrap_or(&name).to_string();
            let events = vec![
                Event::Source { name: saved.clone(), chars },
                Event::User {
                    text: format!("The learner attached the file \"{saved}\" ({chars} characters). Consult it with `search_sources` when it is relevant."),
                    synthetic: true,
                    attachments: vec![],
                },
            ];
            Ok((Ingested::Doc { name: saved, chars }, events))
        } else {
            Err(format!("unsupported file type: .{ext} (supported: PDF, images, text files)"))
        }
    }

    pub fn ingest_file(&mut self, path: &std::path::Path) -> Result<Ingested, String> {
        let (ingested, events) = self.prepare_ingest(path)?;
        for event in events {
            self.push(event)?;
        }
        Ok(ingested)
    }

    /// Prepare files attached to an answer: images are returned as attachment names
    /// (and a synthetic user message carries them to a vision model), text/PDF files
    /// become session sources with a note for `search_sources`.
    pub fn prepare_answer_files(&self, paths: &[std::path::PathBuf]) -> (Vec<String>, Vec<Event>, Vec<String>) {
        let mut images = Vec::new();
        let mut events = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            match self.prepare_ingest(path) {
                Ok((Ingested::Image { name }, evs)) => {
                    images.push(name);
                    events.extend(evs);
                }
                Ok((Ingested::Doc { .. }, evs)) => events.extend(evs),
                Err(e) => errors.push(e),
            }
        }
        if !images.is_empty() {
            events.push(Event::User {
                text: format!("The learner attached image(s) to their answer: {}. Inspect them together with the answer and reasoning.", images.join(", ")),
                synthetic: true,
                attachments: images.clone(),
            });
        }
        (images, events, errors)
    }

    /// `sources/<name>` with a numeric suffix when the name is taken.
    fn unique_source(&self, name: &str, ext: &str) -> std::path::PathBuf {
        let stem: String = name.trim_end_matches(&format!(".{ext}")).chars().take(60).filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
        let stem = if stem.is_empty() { "file".to_string() } else { stem };
        let dir = self.dir.join("sources");
        let mut path = dir.join(format!("{stem}.{ext}"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{stem}-{n}.{ext}"));
            n += 1;
        }
        path
    }

    /// Deliver the learner's answer to the pending question; returns the tool result.
    pub fn answer_pending(&mut self, answer: Answer) -> Result<Value, String> {
        self.answer_pending_with_events(answer, Vec::new())
    }

    /// Deliver the answer and any attachment events (files/notes) that should follow
    /// the question's tool result in the conversation history.
    pub fn answer_pending_with_events(&mut self, answer: Answer, after_events: Vec<Event>) -> Result<Value, String> {
        let card = self.state.pending.clone().ok_or("no pending question")?;
        let q = QuestionArgs::parse(&card.call.arguments, self.probe_target_names()).map_err(|e| e)?;
        let mut result = json!({
            "kind": match q.kind { QuestionKind::Choice => "choice", QuestionKind::FreeText => "free_text" },
            "answer": answer.answer,
            "reasoning": answer.reasoning,
            "dont_know": answer.dont_know,
        });
        if let Some(c) = answer.confidence {
            result["confidence"] = json!(c);
        }
        if let Some(correct) = answer.correct {
            result["correct"] = json!(correct);
        }
        if !answer.attachments.is_empty() {
            result["attachments"] = json!(answer.attachments);
        }
        if let (Some(s), Some(l)) = (q.strand, q.level) {
            result["strand"] = json!(s);
            result["level"] = json!(l);
        }
        self.nudges = 0;
        self.push(Event::Tool { call_id: card.call.id.clone(), name: TOOL_ASK_QUESTION.into(), result: result.clone() })?;
        for event in after_events {
            self.push(event)?;
        }
        if self.state.phase == Phase::Exam {
            if let Some(planned) = self.state.exam.planned {
                let answered = self.state.exam.answered_count();
                if answered >= planned && !self.state.exam.finished() {
                    self.push(Event::User { text: prompts::exam_finished(planned), synthetic: true, attachments: vec![] })?;
                } else if answered < planned
                    && self.state.exam.asked >= planned
                    && self.state.exam.questions.len() < planned
                    && self.state.pending.is_none()
                {
                    let remaining = planned - self.state.exam.questions.len();
                    self.push(Event::User { text: prompts::exam_postponed_reminder(remaining), synthetic: true, attachments: vec![] })?;
                }
            }
        }
        Ok(result)
    }

    /// Postpone the current exam question ("Return later"). The model is told the
    /// question was skipped and continues with the next / postponed question.
    pub fn skip_pending(&mut self) -> Result<(), String> {
        let card = self.state.pending.clone().ok_or("no pending question")?;
        if self.state.phase != Phase::Exam {
            return Err("only exam questions can be postponed".into());
        }
        let result = json!({
            "kind": "exam",
            "answer": "",
            "reasoning": "",
            "dont_know": false,
            "skipped": true,
        });
        self.push(Event::Tool { call_id: card.call.id.clone(), name: TOOL_ASK_QUESTION.into(), result })?;
        if let Some(planned) = self.state.exam.planned {
            if !self.state.exam.finished() {
                let presented = self.state.exam.asked;
                let text = prompts::exam_next_after_skip(planned, presented);
                self.push(Event::User { text, synthetic: true, attachments: vec![] })?;
            }
        }
        Ok(())
    }

    /// Start a practice round on the material studied in this session.
    pub fn start_practice(&mut self, count: usize) -> Result<(), String> {
        if self.state.pending.is_some() {
            return Err("answer the current question first".into());
        }
        let continuing = self.state.phase == Phase::Practice;
        self.nudges = 0;
        if !continuing {
            self.push(Event::Phase { phase: Phase::Practice })?;
        }
        self.push(Event::User {
            text: prompts::practice_intro(count.max(1), continuing),
            synthetic: true,
            attachments: vec![],
        })
    }

    /// Start an exam on what has been learned so far.
    pub fn start_exam(&mut self) -> Result<(), String> {
        if self.state.phase == Phase::Exam {
            return Err("exam already running".into());
        }
        if self.state.pending.is_some() {
            return Err("answer the current question first".into());
        }
        if self.state.plan.done_count() == 0 {
            return Err("nothing to examine yet".into());
        }
        self.phase_before_exam = self.state.phase;
        self.nudges = 0;
        self.push(Event::Phase { phase: Phase::Exam })?;
        self.push(Event::User { text: prompts::exam_intro(&self.cfg.tutor), synthetic: true, attachments: vec![] })
    }

    /// Abandon a running exam and return to the previous phase.
    pub fn abort_exam(&mut self) -> Result<(), String> {
        if self.state.phase != Phase::Exam {
            return Err("no exam running".into());
        }
        let back = if self.state.plan.all_done() { Phase::Done } else if self.phase_before_exam == Phase::Exam { Phase::Teach } else { self.phase_before_exam };
        self.nudges = 0;
        self.push(Event::Phase { phase: back })?;
        self.push(Event::User { text: "The exam was cancelled by the learner. Continue from where the lesson was.".into(), synthetic: true, attachments: vec![] })
    }

    /// Text the learner sees for a pending question card.
    pub fn pending_args(&self) -> Option<Result<QuestionArgs, String>> {
        let card = self.state.pending.as_ref()?;
        Some(QuestionArgs::parse(&card.call.arguments, self.probe_target_names()))
    }

    /// True when the learner has answered a question (the tool result is recorded)
    /// but the model has not replied to that answer yet — e.g. the request failed or
    /// the app was closed in between. Such a session is stuck until the turn is retried.
    pub fn awaiting_model_after_answer(&self) -> bool {
        if self.state.pending.is_some() {
            return false;
        }
        let mut waiting = false;
        for record in &self.records {
            match &record.event {
                Event::Assistant { .. } => waiting = false,
                Event::Tool { name, result, .. } if name == TOOL_ASK_QUESTION => {
                    waiting = result.get("error").is_none();
                }
                _ => {}
            }
        }
        waiting
    }

    // -- model loop -----------------------------------------------------------

    /// Ensure every tool call has a result before the model is called again (crash recovery).
    fn heal_dangling(&mut self) -> Result<(), String> {
        let answered: Vec<String> = self.records.iter().filter_map(|r| match &r.event {
            Event::Tool { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
        let dangling: Vec<ToolCall> = self.records.iter().filter_map(|r| match &r.event {
            Event::Assistant { tool_calls, .. } => Some(tool_calls.iter().filter(|c| !answered.contains(&c.id)).cloned().collect::<Vec<_>>()),
            _ => None,
        })
        .flatten().collect();
        for call in dangling {
            if call.name == TOOL_ASK_QUESTION {
                continue; // the card is re-shown and will be answered
            }
            self.push(Event::Tool { call_id: call.id, name: call.name, result: json!({"status": "resumed after restart"}) })?;
        }
        Ok(())
    }

    /// Messages and tools for the next model call. Attachment names are expanded into
    /// data URLs here; only the two most recent messages with attachments keep their
    /// images, so old screenshots do not eat the context window forever.
    pub fn build_request(&self) -> (Vec<ApiMessage>, Vec<Value>) {
        let system = ApiMessage { role: "system".into(), content: Some(prompts::system_prompt(self.state.phase, &self.state, &self.cfg)), tool_calls: vec![], tool_call_id: None, name: None, attachments: vec![], images: vec![] };
        let tools = tools_for(self.state.phase);
        let with_attachments: Vec<usize> = self.state.api.iter().enumerate().filter(|(_, m)| !m.attachments.is_empty()).map(|(i, _)| i).collect();
        let keep: std::collections::HashSet<usize> = with_attachments.iter().rev().take(2).copied().collect();
        let mut messages = vec![system];
        for (i, message) in self.state.api.iter().enumerate() {
            let mut message = message.clone();
            if !message.attachments.is_empty() {
                if keep.contains(&i) {
                    message.images = self.load_attachments(&message.attachments);
                }
                message.attachments = Vec::new();
            }
            messages.push(message);
        }
        (messages, tools)
    }

    /// Read attached images from `sources/` and encode them as data URLs.
    fn load_attachments(&self, names: &[String]) -> Vec<String> {
        use base64::Engine as _;
        names
            .iter()
            .filter_map(|name| {
                let path = self.dir.join("sources").join(name);
                let bytes = std::fs::read(&path).ok()?;
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                let mime = match ext.as_str() {
                    "jpg" | "jpeg" => "image/jpeg",
                    "gif" => "image/gif",
                    "webp" => "image/webp",
                    "bmp" => "image/bmp",
                    _ => "image/png",
                };
                Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes)))
            })
            .collect()
    }

    /// Prepare a run: heal interrupted turns and re-issue an instruction if the last turn stalled.
    /// Returns `Next::Continue` when the model should be called right away.
    pub fn prepare_run(&mut self) -> Result<Next, String> {
        self.heal_dangling()?;
        if self.state.pending.is_some() {
            return Ok(Next::WaitForAnswer);
        }
        let last_is_assistant = self.state.api.last().is_some_and(|m| m.role == "assistant");
        if last_is_assistant {
            if let Some(text) = self.stall_instruction() {
                self.nudges = 0;
                self.push(Event::User { text, synthetic: true, attachments: vec![] })?;
                return Ok(Next::Continue);
            }
            // In free-form phases (explore / free chat) a plain assistant reply waits
            // for the learner; sending it back with an assistant last message is
            // rejected by some providers ("the last message must have role=user").
            return Ok(Next::Idle);
        }
        Ok(Next::Continue)
    }

    fn stall_instruction(&self) -> Option<String> {
        match self.state.phase {
            Phase::Explore | Phase::Teach | Phase::Practice | Phase::Done => None,
            Phase::Probe => {
                if self.state.probe.ladders.is_empty() {
                    Some(prompts::retry_instruction())
                } else {
                    let (s, l) = self.state.probe.next_target()?;
                    let ladder = &self.state.probe.ladders[s];
                    Some(prompts::probe_instruction(&ladder.strand, l, &ladder.levels[l], ladder.levels.len()))
                }
            }
            Phase::Plan => Some(prompts::retry_instruction()),
            Phase::Exam => {
                if self.state.exam.planned.is_none() || !self.state.exam.finished() {
                    Some(prompts::retry_instruction())
                } else {
                    None
                }
            }
        }
    }

    /// Execute research tool calls (web search, page reads, local/cross-session RAG).
    /// Runs on the tokio runtime; results are delivered via `Engine::complete_calls`.
    pub async fn execute_research_calls(calls: &[ToolCall], session_dir: &std::path::Path) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        for call in calls {
            out.push(Self::execute_research_call(call, session_dir).await);
        }
        out
    }

    /// Execute one research tool call; the result pairs the call id with its value.
    pub async fn execute_research_call(call: &ToolCall, session_dir: &std::path::Path) -> (String, Value) {
        let http = crate::research::http_client();
        let query = call.arguments.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let url = call.arguments.get("url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let result = match call.name.as_str() {
            TOOL_WEB_SEARCH => match crate::research::web_search(&query, &http).await {
                Ok(hits) => json!({ "results": hits.iter().map(|h| json!({"title": h.title, "url": h.url, "snippet": h.snippet})).collect::<Vec<_>>() }),
                Err(e) => json!({ "error": e }),
            },
            TOOL_READ_PAGE => match crate::research::read_page(&url, &http).await {
                Ok(page) => {
                    // Persist the page so later `search_sources` calls see it too.
                    let name: String = url.trim_start_matches("https://").trim_start_matches("http://").chars().take(48).filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == '.').collect();
                    let path = session_dir.join("research").join(format!("{}.md", if name.is_empty() { "page".to_string() } else { name }));
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(&path, format!("# {}\nurl: {}\n{}", page.title, page.url, page.text));
                    json!({ "title": page.title, "url": page.url, "text": page.text })
                }
                Err(e) => json!({ "error": e }),
            },
            TOOL_SEARCH_SOURCES => {
                let hits = crate::rag::search_local(session_dir, &query, 5);
                json!({ "results": hits.iter().map(|h| json!({"source": h.source, "text": h.text})).collect::<Vec<_>>() })
            }
            TOOL_SEARCH_KNOWLEDGE => {
                let hits = crate::rag::search_knowledge(Some(session_dir), &query, 5);
                json!({ "results": hits.iter().map(|h| json!({"source": h.source, "text": h.text})).collect::<Vec<_>>() })
            }
            other => json!({ "error": format!("unknown research tool `{other}`") }),
        };
        (call.id.clone(), result)
    }

    /// Apply one model response. Returns what to do next; when `pending_calls` is
    /// non-empty the caller must execute them (see `execute_research_calls`) and pass
    /// the results to `complete_calls` — only then are the tool results recorded.
    pub fn apply_response(&mut self, response: AssistantResponse) -> Result<Applied, String> {
        if response.text.trim().is_empty() && response.tool_calls.is_empty() {
            return Ok(Applied { next: Next::Idle, error: Some("the model returned an empty response".into()), pending_calls: Vec::new() });
        }
        // During the probe the app picks the target; stamp it into the stored question so the
        // transcript is self-describing even if the model omitted strand/level/purpose.
        let target = self.probe_target_names();
        let calls: Vec<ToolCall> = response
            .tool_calls
            .iter()
            .map(|c| {
                let mut call = ToolCall { id: c.id.clone(), name: c.name.clone(), arguments: c.arguments.clone() };
                if call.name == TOOL_ASK_QUESTION {
                    if let (Some((strand, level)), Some(obj)) = (&target, call.arguments.as_object_mut()) {
                        obj.insert("purpose".into(), json!("probe"));
                        obj.insert("strand".into(), json!(strand));
                        obj.insert("level".into(), json!(level));
                    }
                }
                call
            })
            .collect();
        // State the verdict logic needs, as it was *before* this response was applied by `derive`.
        let pre = PreState {
            awaiting_verdict: self.state.probe_awaiting_verdict,
            exam_not_started: self.state.exam.planned.is_none(),
            ladders_submitted: !self.state.probe.ladders.is_empty(),
        };
        self.push(Event::Assistant { text: response.text.clone(), tool_calls: calls.clone() })?;

        if calls.is_empty() {
            if self.nudges < MAX_NUDGES {
                if let Some(text) = self.stall_instruction() {
                    self.nudges += 1;
                    self.push(Event::User { text, synthetic: true, attachments: vec![] })?;
                    return Ok(Applied { next: Next::Continue, error: None, pending_calls: Vec::new() });
                }
            }
            return Ok(Applied { next: Next::Idle, error: None, pending_calls: Vec::new() });
        }

        let mut error = None;
        let mut question_pending = false;
        let mut results: Vec<Slot> = Vec::with_capacity(calls.len());
        let mut pending_calls: Vec<ToolCall> = Vec::new();
        for call in &calls {
            if question_pending {
                results.push(Slot::Ready(json!({"error": "not executed: an earlier question is still awaiting the learner's answer"})));
                continue;
            }
            if call.name == TOOL_ASK_QUESTION {
                match QuestionArgs::parse(&call.arguments, self.probe_target_names()) {
                    Ok(_) => {
                        question_pending = true;
                        results.push(Slot::Skip); // answered by the learner later
                    }
                    Err(e) => {
                        error = Some(format!("question rejected: {e}"));
                        results.push(Slot::Ready(json!({"error": format!("invalid question: {e}") })));
                    }
                }
                continue;
            }
            if is_async_tool(&call.name) {
                pending_calls.push(call.clone());
                results.push(Slot::Async);
                continue;
            }
            let result = match self.apply_tool(call, &pre) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e.clone());
                    json!({ "error": e })
                }
            };
            results.push(Slot::Ready(result));
        }
        if pending_calls.is_empty() {
            self.record_turn_results(&calls, results)?;
            Ok(Applied { next: if question_pending { Next::WaitForAnswer } else { Next::Continue }, error, pending_calls: Vec::new() })
        } else {
            self.pending_turn = Some(PendingTurn { calls, results, question_pending });
            Ok(Applied { next: Next::Continue, error, pending_calls })
        }
    }

    /// Record the tool results of a finished turn (in call order), then the deferred events.
    fn record_turn_results(&mut self, calls: &[ToolCall], results: Vec<Slot>) -> Result<(), String> {
        for (call, result) in calls.iter().zip(results) {
            match result {
                Slot::Ready(result) => {
                    self.push(Event::Tool { call_id: call.id.clone(), name: call.name.clone(), result })?;
                }
                Slot::Async => {
                    self.push(Event::Tool { call_id: call.id.clone(), name: call.name.clone(), result: json!({"error": "not executed"}) })?;
                }
                Slot::Skip => {} // an accepted question: its result arrives with the answer
            }
        }
        let deferred = std::mem::take(&mut self.deferred);
        for event in deferred {
            self.push(event)?;
        }
        Ok(())
    }

    /// Deliver the results of async research calls; finishes the turn begun by
    /// `apply_response`. Missing results are recorded as errors.
    pub fn complete_calls(&mut self, async_results: Vec<(String, Value)>) -> Result<Applied, String> {
        let Some(turn) = self.pending_turn.take() else {
            return Ok(Applied { next: Next::Continue, error: Some("no turn is awaiting async results".into()), pending_calls: Vec::new() });
        };
        let mut results = turn.results;
        let mut error = None;
        for (index, call) in turn.calls.iter().enumerate() {
            if matches!(results[index], Slot::Async) {
                match async_results.iter().find(|(id, _)| id == &call.id) {
                    Some((_, value)) => results[index] = Slot::Ready(value.clone()),
                    None => {
                        error = Some(format!("research call `{}` produced no result", call.name));
                        results[index] = Slot::Ready(json!({"error": "no result"}));
                    }
                }
            }
        }
        self.record_turn_results(&turn.calls, results)?;
        Ok(Applied { next: if turn.question_pending { Next::WaitForAnswer } else { Next::Continue }, error, pending_calls: Vec::new() })
    }

    fn probe_target_names(&self) -> Option<(String, usize)> {
        if self.state.phase != Phase::Probe {
            return None;
        }
        let (s, l) = self.state.probe.next_target()?;
        Some((self.state.probe.ladders[s].strand.clone(), l))
    }

    /// Execute a non-question tool against the current state; the result is what the model sees.
    fn apply_tool(&mut self, call: &ToolCall, pre: &PreState) -> Result<Value, String> {
        let args = &call.arguments;
        match call.name.as_str() {
            TOOL_SUBMIT_LADDERS => {
                if self.state.phase != Phase::Probe {
                    return Err("submit_ladders is only available during the probe".into());
                }
                if pre.ladders_submitted {
                    return Err("ladders were already submitted".into());
                }
                let ladders: Vec<store::Ladder> = serde_json::from_value(args.get("ladders").cloned().ok_or("missing `ladders`")?).map_err(|e| format!("invalid ladders: {e}"))?;
                store::validate_ladders(&ladders)?;
                if self.state.probe.ladders.is_empty() {
                    return Err("ladders were rejected".into());
                }
                self.inject_probe_step()?;
                let (s, l) = self.state.probe.next_target().ok_or("no probe target")?;
                Ok(json!({ "ok": true, "strands": self.state.probe.ladders.len(), "next": format!("probe strand \"{}\" at level {}", self.state.probe.ladders[s].strand, l) }))
            }
            TOOL_PROBE_VERDICT => {
                if self.state.phase != Phase::Probe {
                    return Err("probe_verdict is only available during the probe".into());
                }
                if !pre.awaiting_verdict {
                    return Err("no probe answer is awaiting a verdict".into());
                }
                let passed = args.get("passed").and_then(|v| v.as_bool()).ok_or("missing boolean `passed`")?;
                let note = args.get("note").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let (strand, level, _) = self.state.probe.attempts.last().cloned().unwrap_or_default();
                // The Assistant event already applied the verdict (via `derive`); now hand over or continue.
                if self.state.probe.resolved() {
                    let summary = prompts::probe_handoff(&self.state);
                    self.defer(Event::Phase { phase: Phase::Plan });
                    self.defer(Event::User { text: summary, synthetic: true, attachments: vec![] });
                    return Ok(json!({ "ok": true, "strand": strand, "level": level, "passed": passed, "note": note, "probe": "complete", "next": "plan" }));
                }
                self.inject_probe_step()?;
                let (ns, nl) = self.state.probe.next_target().ok_or("the probe is complete")?;
                let next = format!("probe strand \"{}\" at level {}", self.state.probe.ladders[ns].strand, nl);
                Ok(json!({ "ok": true, "strand": strand, "level": level, "passed": passed, "note": note, "next": next }))
            }
            TOOL_UPDATE_PLAN => {
                let nodes = args.get("nodes").and_then(|v| v.as_array()).ok_or("missing `nodes`")?;
                let mut seen = std::collections::HashSet::new();
                for n in nodes {
                    let id = n.get("id").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
                    if id.is_empty() || !seen.insert(id.clone()) {
                        return Err(format!("node ids must be non-empty and unique (problem with `{id}`)"));
                    }
                }
                if nodes.is_empty() || nodes.len() > 20 {
                    return Err("provide between 1 and 20 nodes".into());
                }
                let n = nodes.len();
                if self.state.phase == Phase::Plan {
                    self.defer(Event::Phase { phase: Phase::Teach });
                    self.defer(Event::User { text: prompts::teach_handoff(), synthetic: true, attachments: vec![] });
                }
                Ok(json!({ "ok": true, "nodes": n }))
            }
            TOOL_COMPLETE_NODE => {
                if self.state.phase != Phase::Teach && self.state.phase != Phase::Done {
                    return Err("complete_node is only available while teaching".into());
                }
                let id = args.get("node_id").and_then(|v| v.as_str()).ok_or("missing `node_id`")?;
                let node = self.state.plan.node(id).ok_or_else(|| format!("unknown node `{id}`"))?;
                let (title, status) = (node.title.clone(), node.status);
                if status != NodeStatus::Done && status != NodeStatus::NeedsReview {
                    return Err("the node status was not applied".into());
                }
                let done = self.state.plan.done_count();
                let total = self.state.plan.nodes.len();
                if self.state.plan.all_done() && self.state.phase == Phase::Teach {
                    self.defer(Event::Phase { phase: Phase::Done });
                    self.defer(Event::User { text: prompts::all_done_handoff(), synthetic: true, attachments: vec![] });
                }
                Ok(json!({ "ok": true, "node": title, "node_id": id.to_lowercase(), "status": status, "done": done, "total": total, "all_done": done == total }))
            }
            TOOL_SVG_DIAGRAM => {
                let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("diagram").trim().to_string();
                let (svg, _, _) = crate::svg::diagram_from_args(args)?;
                let name = crate::svg::save_svg(&self.dir.join("figures"), &title, &svg)?;
                let caption = args.get("caption").and_then(|v| v.as_str()).unwrap_or("").trim();
                let alt = if caption.is_empty() { title } else { caption.to_string() };
                Ok(json!({
                    "ok": true,
                    "file": name,
                    "markdown": format!("![{}](figure:{})", alt.replace('[', "(").replace(']', ")"), name)
                }))
            }
            TOOL_EXAM_START => {
                if self.state.phase != Phase::Exam {
                    return Err("start_exam is only available during an exam".into());
                }
                if !pre.exam_not_started {
                    return Err("the exam already started".into());
                }
                let requested = args.get("count").and_then(|v| v.as_u64()).ok_or("missing integer `count`")? as usize;
                let t = &self.cfg.tutor;
                let count = requested.clamp(t.exam_min_questions as usize, t.exam_max_questions as usize);
                if count != requested {
                    return Err(format!("count must be between {} and {}", t.exam_min_questions, t.exam_max_questions));
                }
                let done = self.state.plan.done_count();
                Ok(json!({ "ok": true, "count": count, "nodes_available": done }))
            }
            TOOL_EXAM_REPORT => {
                if self.state.phase != Phase::Exam {
                    return Err("exam_report is only available during an exam".into());
                }
                let verdicts = args.get("questions").and_then(|v| v.as_array()).ok_or("missing `questions`")?;
                let planned = self.state.exam.planned.unwrap_or(0);
                if self.state.exam.questions.len() < planned || self.state.exam.questions.iter().any(|q| q.answer.is_none()) {
                    return Err("not all exam questions have been answered yet (postponed questions still remain)".into());
                }
                let asked = self.state.exam.questions.len();
                if verdicts.len() != asked {
                    return Err(format!("expected {asked} verdicts, got {}", verdicts.len()));
                }
                if args.get("summary").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
                    return Err("`summary` must not be empty".into());
                }
                let passed = self.state.exam.report.as_ref().map(|r| r.per_question.iter().filter(|v| v.passed).count()).unwrap_or(0);
                let score = self.state.exam.report.as_ref().map(|r| r.score).unwrap_or(0.0);
                let back = if self.state.plan.all_done() || self.phase_before_exam == Phase::Done {
                    Phase::Done
                } else if matches!(self.phase_before_exam, Phase::Teach | Phase::Practice) {
                    self.phase_before_exam
                } else {
                    Phase::Teach
                };
                self.defer(Event::Phase { phase: back });
                self.defer(Event::User { text: prompts::exam_handoff(score, passed, asked), synthetic: true, attachments: vec![] });
                Ok(json!({ "ok": true, "passed": passed, "total": asked }))
            }
            other => Err(format!("unknown tool `{other}`")),
        }
    }

    fn inject_probe_step(&mut self) -> Result<(), String> {
        let (s, l) = self.state.probe.next_target().ok_or("the probe is complete")?;
        let ladder = &self.state.probe.ladders[s];
        let text = prompts::probe_instruction(&ladder.strand, l, &ladder.levels[l], ladder.levels.len());
        self.defer(Event::User { text, synthetic: true, attachments: vec![] });
        Ok(())
    }

    /// The visible items with the streaming text of the turn in progress appended.
    pub fn items_with_streaming<'a>(&'a self, streaming: &'a str) -> Vec<&'a Item> {
        let _ = streaming;
        self.state.items.iter().collect()
    }
}

/// Run model turns until the learner's input is needed (or the turn ends).
pub async fn run(engine: &mut Engine, client: &LlmClient, mut on_text: impl FnMut(String)) -> Result<Next, String> {
    match engine.prepare_run()? {
        Next::WaitForAnswer => return Ok(Next::WaitForAnswer),
        Next::Idle => return Ok(Next::Idle),
        Next::Continue => {}
    }
    for _ in 0..MAX_STEPS {
        let (messages, tools) = engine.build_request();
        let response = client.chat_stream(&messages, &tools, |d| on_text(d)).await.map_err(|e| e.to_string())?;
        let applied = engine.apply_response(response)?;
        if let Some(e) = applied.error {
            log::warn!("tool error: {e}");
        }
        if !applied.pending_calls.is_empty() {
            let results = Engine::execute_research_calls(&applied.pending_calls, &engine.dir).await;
            let applied = engine.complete_calls(results)?;
            if let Some(e) = applied.error {
                log::warn!("research error: {e}");
            }
        }
        match applied.next {
            Next::Continue => continue,
            other => return Ok(other),
        }
    }
    Err("too many model steps in one turn".into())
}

/// Convenience for tests and the UI: a one-shot non-streaming turn.
pub async fn run_once(engine: &mut Engine, client: &LlmClient) -> Result<Applied, LlmError> {
    let (messages, tools) = engine.build_request();
    let response = client.chat(&messages, &tools).await?;
    let applied = engine.apply_response(response).map_err(LlmError::Protocol)?;
    if !applied.pending_calls.is_empty() {
        let results = Engine::execute_research_calls(&applied.pending_calls, &engine.dir).await;
        let applied = engine.complete_calls(results).map_err(LlmError::Protocol)?;
        return Ok(applied);
    }
    Ok(applied)
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, name: &str, args: serde_json::Value) -> crate::llm::ToolCall {
        crate::llm::ToolCall { id: id.into(), name: name.into(), arguments: args }
    }

    /// Isolated HOME so sessions and the knowledge base do not leak between tests.
    fn sandbox_home(tag: &str) -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("lh-runner-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("HOME", &dir);
        guard
    }

    #[test]
    fn async_tools_round_trip_through_complete_calls() {
        let _guard = sandbox_home("async");
        let cfg = Config::default();
        let mut engine = Engine::create("Квантовая механика", &cfg).unwrap();
        // The model searches, then asks; the question must stay pending until the
        // research result is delivered.
        let response = AssistantResponse {
            text: "Сейчас проверю.".into(),
            finish_reason: None,
            tool_calls: vec![
                call("c1", TOOL_WEB_SEARCH, json!({"query": "quantum mechanics syllabus"})),
                call("c2", TOOL_ASK_QUESTION, json!({"question": "Q?", "kind": "free_text", "purpose": "probe", "correct_answer": "A", "strand": "s", "level": 0})),
            ],
        };
        let applied = engine.apply_response(response).unwrap();
        assert_eq!(applied.pending_calls.len(), 1);
        assert_eq!(applied.pending_calls[0].id, "c1");
        // No tool result recorded yet.
        assert!(!engine.records.iter().any(|r| matches!(&r.event, Event::Tool { call_id, .. } if call_id == "c1")));
        let done = engine.complete_calls(vec![("c1".into(), json!({"results": [{"title": "Syllabus"}]}))]).unwrap();
        assert_eq!(done.next, Next::WaitForAnswer, "the question is pending after research completes");
        // Both the search result and the question are in the api history, in call order.
        let roles: Vec<(&str, Option<&str>)> = engine.state.api.iter().map(|m| (m.role.as_str(), m.tool_call_id.as_deref())).collect();
        let c1_pos = roles.iter().position(|(r, id)| *r == "tool" && *id == Some("c1")).unwrap();
        assert!(c1_pos > 0);
        assert!(engine.state.pending.is_some());
    }

    #[test]
    fn missing_research_results_are_recorded_as_errors() {
        let _guard = sandbox_home("missing");
        let cfg = Config::default();
        let mut engine = Engine::create("Теория графов", &cfg).unwrap();
        let response = AssistantResponse { text: String::new(), finish_reason: None, tool_calls: vec![call("c9", TOOL_READ_PAGE, json!({"url": "https://x.example"}))] };
        let applied = engine.apply_response(response).unwrap();
        assert_eq!(applied.pending_calls.len(), 1);
        let done = engine.complete_calls(Vec::new()).unwrap();
        assert!(done.error.is_some());
        let result = engine.records.iter().find_map(|r| match &r.event { Event::Tool { call_id, result, .. } if call_id == "c9" => Some(result.clone()), _ => None }).unwrap();
        assert!(result.get("error").is_some());
    }

    #[test]
    fn exploration_session_converts_to_probe() {
        let _guard = sandbox_home("explore");
        let cfg = Config::default();
        let mut engine = Engine::create_exploration("машинное обучение слишком обширно", &cfg).unwrap();
        assert_eq!(engine.state.phase, Phase::Explore);
        assert!(engine.state.api.iter().any(|m| m.content.as_deref().unwrap_or("").contains("candidate topics")));
        engine.begin_learning("линейная регрессия").unwrap();
        assert_eq!(engine.state.phase, Phase::Probe);
        let last = engine.state.api.last().unwrap();
        assert!(last.content.as_deref().unwrap_or("").contains("линейная регрессия"));
        assert!(engine.begin_learning("again").is_err(), "cannot begin twice");
    }

    #[test]
    fn practice_round_switches_phase_and_prompts_model() {
        let _guard = sandbox_home("practice");
        let cfg = Config::default();
        let mut engine = Engine::create("Векторы", &cfg).unwrap();
        engine.start_practice(cfg.tutor.practice_questions as usize).unwrap();
        assert_eq!(engine.state.phase, Phase::Practice);
        let last = engine.state.api.last().unwrap();
        let text = last.content.as_deref().unwrap_or("");
        assert!(text.contains("practice session") && text.contains(&cfg.tutor.practice_questions.to_string()));
    }

    #[test]
    fn skipping_exam_question_postpones_it_and_prompts_next() {
        let _guard = sandbox_home("skip");
        let cfg = Config::default();
        let mut engine = Engine::create("Векторы", &cfg).unwrap();
        engine.push(Event::Phase { phase: Phase::Exam }).unwrap();
        let response = AssistantResponse {
            text: String::new(),
            finish_reason: None,
            tool_calls: vec![
                call("e1", TOOL_EXAM_START, json!({"count": 2})),
                call("q1", TOOL_ASK_QUESTION, json!({"question": "Q1?", "kind": "free_text", "purpose": "exam", "correct_answer": "A"})),
            ],
        };
        engine.apply_response(response).unwrap();
        assert!(engine.state.pending.is_some());
        assert_eq!(engine.state.exam.questions.len(), 1);
        engine.skip_pending().unwrap();
        assert!(engine.state.pending.is_none());
        assert!(engine.state.exam.questions.is_empty(), "postponed question leaves the active list");
        let last = engine.state.api.last().unwrap();
        assert_eq!(last.role, "user");
        assert!(last.content.as_deref().unwrap_or("").contains("postponed"));
    }

    #[test]
    fn waiting_explore_chat_is_not_resumed_into_assistant_last_request() {
        let now = chrono::Utc::now();
        let records: Vec<store::Record> = vec![
            store::Record { at: now, event: Event::Header { title: "Орфография".into(), created: now } },
            store::Record { at: now, event: Event::Phase { phase: Phase::Explore } },
            store::Record { at: now, event: Event::User { text: "What should I learn?".into(), synthetic: true, attachments: vec![] } },
            store::Record { at: now, event: Event::Assistant { text: "Что именно тебя интересует?".into(), tool_calls: vec![] } },
        ];
        let state = store::derive(&records);
        let mut engine = Engine {
            dir: std::env::temp_dir(),
            records,
            state,
            cfg: Config::default(),
            nudges: 0,
            phase_before_exam: Phase::Teach,
            deferred: Vec::new(),
            pending_turn: None,
        };
        let before = engine.state.api.len();
        // Reopening the session calls prepare_run; it must not send a request whose
        // last message is the assistant reply (providers reject that with HTTP 400).
        assert_eq!(engine.prepare_run().unwrap(), Next::Idle);
        assert_eq!(engine.state.api.len(), before);
    }

    #[test]
    fn awaiting_model_after_answer_detects_dangling_answer() {
        let now = chrono::Utc::now();
        let engine_with = |records: Vec<store::Record>| {
            let state = store::derive(&records);
            Engine { dir: std::env::temp_dir(), records, state, cfg: Config::default(), nudges: 0, phase_before_exam: Phase::Teach, deferred: Vec::new(), pending_turn: None }
        };
        let mut records = vec![
            store::Record { at: now, event: Event::Header { title: "Тема".into(), created: now } },
            store::Record { at: now, event: Event::Phase { phase: Phase::Teach } },
            store::Record { at: now, event: Event::Assistant { text: String::new(), tool_calls: vec![ToolCall { id: "q1".into(), name: TOOL_ASK_QUESTION.into(), arguments: json!({"question": "Q?", "kind": "free_text", "purpose": "check"}) }] } },
        ];
        assert!(!engine_with(records.clone()).awaiting_model_after_answer(), "question is still pending");
        records.push(store::Record { at: now, event: Event::Tool { call_id: "q1".into(), name: TOOL_ASK_QUESTION.into(), result: json!({"answer": "x", "reasoning": "x", "dont_know": false}) } });
        assert!(engine_with(records.clone()).awaiting_model_after_answer(), "answer recorded but the model has not replied");
        records.push(store::Record { at: now, event: Event::Assistant { text: "Спасибо!".into(), tool_calls: vec![] } });
        assert!(!engine_with(records).awaiting_model_after_answer(), "the model replied");
    }

    #[test]
    fn attached_files_ingest_and_expand_into_data_urls() {
        let _guard = sandbox_home("attach");
        let cfg = Config::default();
        let mut engine = Engine::create("Оптические иллюзии", &cfg).unwrap();
        // A tiny PNG and a text note.
        let dir = std::env::temp_dir().join(format!("lh-attach-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("chart.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nfake-image-bytes").unwrap();
        let note = dir.join("notes.txt");
        std::fs::write(&note, "Заметки к теме: иллюзия Мюллера-Лайера.").unwrap();

        let image = engine.ingest_file(&png).unwrap();
        assert_eq!(image, Ingested::Image { name: "chart.png".into() });
        let doc = engine.ingest_file(&note).unwrap();
        assert!(matches!(doc, Ingested::Doc { ref name, chars } if name == "notes.txt" && chars > 0), "got {doc:?}");

        engine.send_user_text_with("вот график", &["chart.png".into()]).unwrap();
        let (messages, _) = engine.build_request();
        let user = messages.iter().find(|m| m.role == "user" && m.content.as_deref() == Some("вот график")).expect("user message");
        assert_eq!(user.images.len(), 1);
        assert!(user.images[0].starts_with("data:image/png;base64,"), "got {}", user.images[0]);
        // The doc raised a Source event and a note for the model.
        assert!(engine.state.items.iter().any(|i| matches!(i, crate::store::Item::Source { name, .. } if name == "notes.txt")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exploration_without_topic_asks_instead_of_assuming() {
        let _guard = sandbox_home("empty-explore");
        let cfg = Config::default();
        let engine = Engine::create_exploration("", &cfg).unwrap();
        assert_eq!(engine.state.phase, Phase::Explore);
        assert_eq!(engine.state.title, "Выбор темы");
        // No visible user message: the learner writes themselves in the chat.
        assert!(!engine.state.items.iter().any(|i| matches!(i, crate::store::Item::UserText(_))));
        let instruction = engine.state.api.iter().rev().find(|m| m.role == "user").unwrap();
        assert!(instruction.content.as_deref().unwrap_or("").contains("Ask them in one short message"));
        // With a topic the behaviour is unchanged: it becomes the first message.
        let engine2 = Engine::create_exploration("линейная алгебра", &cfg).unwrap();
        assert!(engine2.state.items.iter().any(|i| matches!(i, crate::store::Item::UserText(t) if t == "линейная алгебра")));
    }

    #[test]
    fn prior_knowledge_links_to_earlier_sessions() {
        let _guard = sandbox_home("prior");
        let cfg = Config::default();
        // An earlier session about eigenvalues.
        let first = Engine::create("Собственные значения и векторы", &cfg).unwrap();
        drop(first);
        // A new session on a related topic must be offered the earlier material.
        let engine = Engine::create("Собственные значения в машинном обучении", &cfg).unwrap();
        let prior = engine.state.api.iter().any(|m| {
            m.content.as_deref().unwrap_or("").contains("already studied related material")
        });
        assert!(prior, "the new session should mention earlier related sessions");
    }
}
