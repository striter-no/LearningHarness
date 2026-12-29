//! Session storage and the state derived from it.
//!
//! A session lives in `~/.learningharness/sessions/<тема>/`:
//!
//! - `transcript.jsonl` — append-only event log; the single source of truth. Everything else is
//!   derived by replaying it, which is also how a session resumes where it stopped.
//! - `plan.md` — the learning plan (readable in Obsidian, includes a mermaid dependency graph).
//! - `status.md` — where the learner is: phase, current node, journal, exam results.
//! - `exam-<timestamp>.md` — one report per exam.

use crate::agent::tools::{ToolCall, TOOL_ASK_QUESTION, TOOL_COMPLETE_NODE, TOOL_EXAM_REPORT, TOOL_EXAM_START, TOOL_PROBE_VERDICT, TOOL_SUBMIT_LADDERS, TOOL_UPDATE_PLAN};
use crate::agent::tools::Phase;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    Header {
        title: String,
        created: DateTime<Utc>,
    },
    /// Text from the learner, or a synthetic instruction injected by the app on the learner's behalf.
    User {
        text: String,
        #[serde(default)]
        synthetic: bool,
        /// Names of attached image files (stored in the session's `sources/`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<String>,
    },
    /// One model response (its text plus any tool calls).
    Assistant {
        #[serde(default)]
        text: String,
        #[serde(default)]
        tool_calls: Vec<ToolCall>,
    },
    /// The result of a tool call, as delivered back to the model.
    Tool {
        call_id: String,
        name: String,
        result: serde_json::Value,
    },
    Phase {
        phase: Phase,
    },
    /// The learner attached a source document (e.g. a PDF) to the session.
    Source {
        name: String,
        chars: usize,
    },
}

/// One line of `transcript.jsonl`: the event plus when it happened.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub event: Event,
}

// ---------------------------------------------------------------------------
// Derived state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Pending,
    Current,
    Done,
    NeedsReview,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanNode {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub status: NodeStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub nodes: Vec<PlanNode>,
    /// `(prerequisite, dependent)`
    pub edges: Vec<(String, String)>,
}

impl Plan {
    pub fn node(&self, id: &str) -> Option<&PlanNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut PlanNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn done_count(&self) -> usize {
        self.nodes.iter().filter(|n| n.status == NodeStatus::Done).count()
    }

    pub fn all_done(&self) -> bool {
        !self.nodes.is_empty() && self.nodes.iter().all(|n| n.status == NodeStatus::Done)
    }

    pub fn current(&self) -> Option<&PlanNode> {
        self.nodes.iter().find(|n| n.status == NodeStatus::Current)
    }

    /// Nodes without an incoming edge (roots of the dependency graph).
    pub fn roots(&self) -> Vec<&PlanNode> {
        self.nodes
            .iter()
            .filter(|n| !self.edges.iter().any(|(_, to)| to == &n.id))
            .collect()
    }

    pub fn children(&self, id: &str) -> Vec<&PlanNode> {
        self.edges
            .iter()
            .filter(|(from, _)| from == id)
            .filter_map(|(_, to)| self.node(to))
            .collect()
    }
}

/// An ordered ladder of difficulty levels for one strand of prerequisite knowledge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ladder {
    pub strand: String,
    /// From easiest to hardest.
    pub levels: Vec<String>,
}

/// Bisection bookkeeping for one strand: `lo` is the highest level demonstrably held
/// (`-1` = none), `hi` the lowest level where the learner ran out (`levels.len()` = none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrandProgress {
    pub lo: i32,
    pub hi: i32,
}

impl StrandProgress {
    pub fn new(n: usize) -> Self {
        Self { lo: -1, hi: n as i32 }
    }

    pub fn resolved(&self) -> bool {
        self.hi - self.lo <= 1
    }

    pub fn next_level(&self) -> Option<usize> {
        (!self.resolved()).then_some(((self.lo + self.hi) / 2) as usize)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeState {
    pub ladders: Vec<Ladder>,
    pub progress: Vec<StrandProgress>,
    /// `(strand, level, passed)` in the order the probes were answered.
    pub attempts: Vec<(String, usize, bool)>,
}

impl ProbeState {
    pub fn current_strand(&self) -> Option<usize> {
        self.progress.iter().position(|p| !p.resolved())
    }

    pub fn next_target(&self) -> Option<(usize, usize)> {
        let strand = self.current_strand()?;
        let level = self.progress[strand].next_level()?;
        Some((strand, level))
    }

    pub fn resolved(&self) -> bool {
        !self.ladders.is_empty() && self.progress.iter().all(StrandProgress::resolved)
    }

    /// The frontier for one strand: what is held and where the learner ran out.
    pub fn frontier(&self, strand: usize) -> (Option<String>, Option<String>) {
        let ladder = &self.ladders[strand];
        let p = &self.progress[strand];
        let held = (p.lo >= 0).then(|| ladder.levels[p.lo as usize].clone());
        let edge = ((p.hi as usize) < ladder.levels.len()).then(|| ladder.levels[p.hi as usize].clone());
        (held, edge)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub answer: String,
    #[serde(default)]
    pub reasoning: String,
    #[serde(default)]
    pub confidence: Option<u8>,
    /// For choice questions, graded by the app.
    #[serde(default)]
    pub correct: Option<bool>,
    #[serde(default)]
    pub dont_know: bool,
    /// Image files attached to the answer (names in the session's `sources/`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// The exam question was postponed with "Return later".
    #[serde(default)]
    pub skipped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub passed: bool,
    pub comment: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExamQuestion {
    pub call_id: String,
    pub node_id: Option<String>,
    pub question: String,
    pub answer: Option<Answer>,
    pub verdict: Option<Verdict>,
    pub shown_at: Option<DateTime<Utc>>,
    pub answered_at: Option<DateTime<Utc>>,
    /// Seconds from showing the question to receiving the answer.
    pub duration_secs: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExamState {
    pub planned: Option<usize>,
    /// Active (non-postponed) exam questions in the order they will be graded.
    pub questions: Vec<ExamQuestion>,
    /// Total `ask_question` calls in this exam, including postponed ones.
    pub asked: usize,
    pub started_at: Option<DateTime<Utc>>,
    pub report: Option<ExamReport>,
}

impl ExamState {
    pub fn finished(&self) -> bool {
        self.report.is_some()
    }

    pub fn answered_count(&self) -> usize {
        self.questions.iter().filter(|q| q.answer.is_some()).count()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExamReport {
    pub per_question: Vec<Verdict>,
    /// Share of questions passed, `0.0..=1.0`.
    pub score: f64,
    pub summary: String,
    pub finished: DateTime<Utc>,
    #[serde(default)]
    pub question_texts: Vec<String>,
    #[serde(default)]
    pub question_durations: Vec<u64>,
    #[serde(default)]
    pub duration_secs: u64,
}

/// A question shown to the learner, awaiting or showing an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionCard {
    pub call: ToolCall,
    pub answer: Option<Answer>,
}

/// Visible conversation items, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    UserText(String),
    AssistantText(String),
    Question(QuestionCard),
    Phase(Phase),
    ExamReport(ExamReport),
    Notice(String),
    /// An attached source document with its character count (0 for images).
    Source { name: String, chars: usize },
}

#[derive(thiserror::Error, Debug)]
pub enum StoreError {
    #[error("I/O error on {path}: {source}")]
    Io { path: PathBuf, #[source] source: std::io::Error },
    #[error("invalid session data in {path}: {message}")]
    Data { path: PathBuf, message: String },
}

pub struct Store {
    pub dir: PathBuf,
    file: fs::File,
}

impl Store {
    pub fn sessions_root() -> PathBuf {
        crate::config::sessions_dir()
    }

    /// Open (or create) the session directory for `title`.
    pub fn create(title: &str) -> Result<Store, StoreError> {
        let root = Self::sessions_root();
        fs::create_dir_all(&root).map_err(|source| StoreError::Io { path: root.clone(), source })?;
        let mut dir = root.join(slug(title));
        let mut n = 2;
        while dir.exists() {
            dir = root.join(format!("{}-{n}", slug(title)));
            n += 1;
        }
        fs::create_dir_all(&dir).map_err(|source| StoreError::Io { path: dir.clone(), source })?;
        let path = dir.join("transcript.jsonl");
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|source| StoreError::Io { path, source })?;
        Ok(Store { dir, file })
    }

    pub fn open(dir: impl Into<PathBuf>) -> Result<Store, StoreError> {
        let dir = dir.into();
        let path = dir.join("transcript.jsonl");
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|source| StoreError::Io { path, source })?;
        Ok(Store { dir, file })
    }

    pub fn append(&mut self, event: &Event) -> Result<DateTime<Utc>, StoreError> {
        let at = Utc::now();
        let record = Record { at, event: event.clone() };
        let mut line = serde_json::to_vec(&record).expect("record serialises");
        line.push(b'\n');
        self.file
            .write_all(&line)
            .and_then(|_| self.file.flush())
            .map_err(|source| StoreError::Io { path: self.dir.join("transcript.jsonl"), source })?;
        Ok(at)
    }

    pub fn load(dir: &Path) -> Result<Vec<Record>, StoreError> {
        let path = dir.join("transcript.jsonl");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => return Err(StoreError::Io { path, source }),
        };
        let mut events = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Record>(line) {
                Ok(event) => events.push(event),
                Err(e) => {
                    log::warn!("skipping corrupt transcript line {} in {}: {e}", i + 1, path.display());
                }
            }
        }
        Ok(events)
    }

    /// Every existing session directory with its title, newest activity first.
    pub fn list() -> Vec<SessionSummary> {
        let root = Self::sessions_root();
        let mut out: Vec<SessionSummary> = Vec::new();
        let Ok(entries) = fs::read_dir(&root) else { return out };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Ok(events) = Self::load(&dir) else { continue };
            if events.is_empty() {
                let _ = fs::remove_dir(&dir);
                continue;
            }
            let state = derive(&events);
            out.push(SessionSummary {
                title: state.title.clone(),
                dir,
                phase: state.phase,
                updated: state.updated.unwrap_or_default(),
                done: state.plan.done_count(),
                total: state.plan.nodes.len(),
            });
        }
        // Newest activity first; the title breaks ties so the order never flickers
        // between refreshes (sessions touched within the same second).
        out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.title.cmp(&b.title)));
        out
    }
}

#[derive(Clone, Debug)]
pub struct SessionSummary {
    pub title: String,
    pub dir: PathBuf,
    pub phase: Phase,
    pub updated: DateTime<Utc>,
    pub done: usize,
    pub total: usize,
}

/// Everything replaying the transcript yields.
#[derive(Clone, Debug, Default)]
pub struct SessionState {
    pub title: String,
    pub created: Option<DateTime<Utc>>,
    pub updated: Option<DateTime<Utc>>,
    pub phase: Phase,
    pub plan: Plan,
    pub probe: ProbeState,
    pub exam: ExamState,
    pub items: Vec<Item>,
    /// Messages to send to the model (without the system prompt).
    pub api: Vec<ApiMessage>,
    /// The most recent question that has not been answered yet.
    pub pending: Option<QuestionCard>,
    /// A probe answer was given and the model has not yet recorded its verdict.
    pub probe_awaiting_verdict: bool,
    /// Journal lines for `status.md`: `(time, text)`.
    pub journal: Vec<(DateTime<Utc>, String)>,
}

/// A message in the OpenAI chat format.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiMessage {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ApiToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Names of attached image files (expanded into data URLs at request time).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Ready data URLs; set by `Engine::build_request`, never persisted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ApiFunction,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiFunction {
    pub name: String,
    /// JSON-encoded arguments string.
    pub arguments: String,
}

impl ApiMessage {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: "user".into(), content: Some(text.into()), tool_calls: vec![], tool_call_id: None, name: None, attachments: vec![], images: vec![] }
    }

    pub fn tool_result(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self { role: "tool".into(), content: Some(content.into()), tool_calls: vec![], tool_call_id: Some(call_id.into()), name: None, attachments: vec![], images: vec![] }
    }
}

fn args_str(args: &serde_json::Value, key: &str) -> Option<String> {
    args.get(key)?.as_str().map(str::to_string)
}

fn args_bool(args: &serde_json::Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Replay the events into the full session state.
pub fn derive(records: &[Record]) -> SessionState {
    let mut s = SessionState::default();
    for Record { at, event } in records {
        s.updated = Some(*at);
        match event {
            Event::Header { title, created } => {
                s.title = title.clone();
                s.created = Some(*created);
                s.updated = Some(*created);
            }
            Event::User { text, synthetic, attachments } => {
                let mut message = ApiMessage::user(text);
                message.attachments = attachments.clone();
                s.api.push(message);
                if !*synthetic {
                    if !text.trim().is_empty() {
                        s.items.push(Item::UserText(text.clone()));
                    }
                    // Attached images show as name chips under the message.
                    for name in attachments {
                        s.items.push(Item::Source { name: name.clone(), chars: 0 });
                    }
                }
            }
            Event::Assistant { text, tool_calls } => {
                if !text.trim().is_empty() {
                    s.items.push(Item::AssistantText(text.clone()));
                }
                let api_calls: Vec<ApiToolCall> = tool_calls
                    .iter()
                    .map(|c| ApiToolCall {
                        id: c.id.clone(),
                        kind: "function".into(),
                        function: ApiFunction {
                            name: c.name.clone(),
                            arguments: c.arguments.to_string(),
                        },
                    })
                    .collect();
                if api_calls.is_empty() {
                    if !text.trim().is_empty() {
                        s.api.push(ApiMessage {
                            role: "assistant".into(),
                            content: Some(text.clone()),
                            tool_calls: vec![],
                            tool_call_id: None,
                            name: None,
                            attachments: vec![],
                            images: vec![],
                        });
                    }
                } else {
                    s.api.push(ApiMessage {
                        role: "assistant".into(),
                        content: (!text.trim().is_empty()).then(|| text.clone()),
                        tool_calls: api_calls,
                        tool_call_id: None,
                        name: None,
                        attachments: vec![],
                        images: vec![],
                    });
                }
                for call in tool_calls {
                    match call.name.as_str() {
                        TOOL_ASK_QUESTION => {
                            let card = QuestionCard { call: call.clone(), answer: None };
                            s.items.push(Item::Question(card.clone()));
                            s.pending = Some(card);
                            let purpose = args_str(&call.arguments, "purpose").unwrap_or_default();
                            if matches!(purpose.as_str(), "predict" | "check" | "exam") {
                                if let Some(node) = args_str(&call.arguments, "node_id").and_then(|id| s.plan.node_mut(&id)) {
                                    if node.status == NodeStatus::Pending {
                                        node.status = NodeStatus::Current;
                                    }
                                }
                            }
                            if s.phase == Phase::Exam {
                                s.exam.asked += 1;
                                s.exam.questions.push(ExamQuestion {
                                    call_id: call.id.clone(),
                                    node_id: args_str(&call.arguments, "node_id"),
                                    question: args_str(&call.arguments, "question").unwrap_or_default(),
                                    answer: None,
                                    verdict: None,
                                    shown_at: Some(*at),
                                    answered_at: None,
                                    duration_secs: None,
                                });
                            }
                        }
                        TOOL_SUBMIT_LADDERS => {
                            if let Some(ladders) = call.arguments.get("ladders").and_then(|v| serde_json::from_value::<Vec<Ladder>>(v.clone()).ok()) {
                                if s.probe.ladders.is_empty() && validate_ladders(&ladders).is_ok() {
                                    s.probe.progress = ladders.iter().map(|l| StrandProgress::new(l.levels.len())).collect();
                                    s.probe.ladders = ladders;
                                }
                            }
                        }
                        TOOL_UPDATE_PLAN => {
                            if let Some(nodes) = call.arguments.get("nodes").and_then(|v| v.as_array()) {
                                let mut plan = Plan::default();
                                for n in nodes {
                                    let id = args_str(n, "id").unwrap_or_default().trim().to_lowercase();
                                    if id.is_empty() {
                                        continue;
                                    }
                                    let status = s.plan.node(&id).map(|old| old.status).unwrap_or(NodeStatus::Pending);
                                    plan.nodes.push(PlanNode {
                                        id,
                                        title: args_str(n, "title").unwrap_or_default(),
                                        summary: args_str(n, "summary").unwrap_or_default(),
                                        status,
                                    });
                                }
                                if let Some(edges) = call.arguments.get("edges").and_then(|v| v.as_array()) {
                                    for e in edges {
                                        let (Some(from), Some(to)) = (args_str(e, "from").map(|v| v.trim().to_lowercase()), args_str(e, "to").map(|v| v.trim().to_lowercase())) else { continue };
                                        if plan.node(&from).is_some() && plan.node(&to).is_some() {
                                            plan.edges.push((from, to));
                                        }
                                    }
                                }
                                if !plan.nodes.is_empty() {
                                    s.plan = plan;
                                    s.items.push(Item::Notice(String::new()));
                                }
                            }
                        }
                        TOOL_COMPLETE_NODE => {
                            let id = args_str(&call.arguments, "node_id").map(|v| v.trim().to_lowercase());
                            let status = match args_str(&call.arguments, "status").as_deref() {
                                Some("needs_review") => Some(NodeStatus::NeedsReview),
                                Some("skipped") => Some(NodeStatus::Done),
                                _ => Some(NodeStatus::Done),
                            };
                            if let (Some(id), Some(status)) = (id, status) {
                                let Some(node) = s.plan.node_mut(&id) else { continue };
                                node.status = status;
                                let text = match status {
                                    NodeStatus::Done => format!("узел «{}» завершён", node.title),
                                    NodeStatus::NeedsReview => format!("узел «{}» нужно повторить", node.title),
                                    _ => unreachable!(),
                                };
                                s.journal.push((*at, text));
                            }
                        }
                        TOOL_PROBE_VERDICT => {
                            if !s.probe_awaiting_verdict {
                                continue;
                            }
                            s.probe_awaiting_verdict = false;
                            let passed = args_bool(&call.arguments, "passed");
                            let Some((strand, level)) = s.probe.next_target() else { continue };
                            let p = &mut s.probe.progress[strand];
                            if passed { p.lo = level as i32; } else { p.hi = level as i32; }
                            s.probe.attempts.push((s.probe.ladders[strand].strand.clone(), level, passed));
                        }
                        TOOL_EXAM_START => {
                            if let Some(n) = call.arguments.get("count").and_then(|v| v.as_u64()) {
                                s.exam.planned = Some(n as usize);
                            }
                        }
                        TOOL_EXAM_REPORT => {
                            let verdicts: Vec<Verdict> = call
                                .arguments
                                .get("questions")
                                .and_then(|v| serde_json::from_value::<Vec<Verdict>>(v.clone()).ok())
                                .unwrap_or_default();
                            let summary = args_str(&call.arguments, "summary").unwrap_or_default();
                            let planned = s.exam.planned.unwrap_or(s.exam.questions.len());
                            let ready = !s.exam.questions.is_empty()
                                && s.exam.questions.len() >= planned
                                && s.exam.questions.iter().all(|q| q.answer.is_some())
                                && verdicts.len() == s.exam.questions.len();
                            if !ready || s.exam.report.is_some() {
                                continue;
                            }
                            let passed = verdicts.iter().filter(|v| v.passed).count();
                            let score = if verdicts.is_empty() { 0.0 } else { passed as f64 / verdicts.len() as f64 };
                            for (q, v) in s.exam.questions.iter_mut().zip(verdicts.iter()) {
                                q.verdict = Some(v.clone());
                            }
                            let question_texts: Vec<String> = s.exam.questions.iter().map(|q| q.question.clone()).collect();
                            let question_durations: Vec<u64> = s.exam.questions.iter().map(|q| q.duration_secs.unwrap_or(0)).collect();
                            let duration_secs = s
                                .exam
                                .started_at
                                .map(|start| (*at - start).num_seconds().max(0) as u64)
                                .unwrap_or_else(|| question_durations.iter().sum());
                            let report = ExamReport {
                                per_question: verdicts,
                                score,
                                summary,
                                finished: *at,
                                question_texts,
                                question_durations,
                                duration_secs,
                            };
                            s.items.push(Item::ExamReport(report.clone()));
                            s.journal.push((report.finished, format!("экзамен: {}/{} ({:.0}%), {} с", passed, s.exam.questions.len(), report.score * 100.0, duration_secs)));
                            s.exam.report = Some(report);
                        }
                        _ => {}
                    }
                }
            }
            Event::Tool { call_id, name: _, result } => {
                s.api.push(ApiMessage {
                    role: "tool".into(),
                    content: Some(result.to_string()),
                    tool_calls: vec![],
                    tool_call_id: Some(call_id.clone()),
                    name: None,
                    attachments: vec![],
                    images: vec![],
                });
                if s.pending.as_ref().is_some_and(|c| c.call.id == *call_id) {
                    if s.phase == Phase::Probe && args_str(&s.pending.as_ref().unwrap().call.arguments, "purpose").as_deref() == Some("probe") {
                        s.probe_awaiting_verdict = true;
                    }
                    if let Some(Item::Question(card)) = s.items.iter_mut().rev().find(|i| matches!(i, Item::Question(c) if c.call.id == *call_id)) {
                        if let Ok(answer) = serde_json::from_value::<Answer>(result.clone()) {
                            card.answer = Some(answer.clone());
                            if s.phase == Phase::Exam {
                                if answer.skipped {
                                    s.exam.questions.retain(|q| q.call_id != *call_id);
                                } else if let Some(q) = s.exam.questions.iter_mut().find(|q| q.call_id == *call_id) {
                                    q.answered_at = Some(*at);
                                    q.duration_secs = q.shown_at.map(|shown| (*at - shown).num_seconds().max(0) as u64);
                                    q.answer = Some(answer);
                                }
                            }
                        }
                    }
                    s.pending = None;
                }
            }
            Event::Phase { phase } => {
                // Only transitions are announced: the header always shows the current
                // phase, so announcing the session's initial phase would duplicate it.
                if s.phase != *phase {
                    s.phase = *phase;
                    if *phase == Phase::Exam {
                        s.exam = ExamState { started_at: Some(*at), ..Default::default() };
                    }
                    s.items.push(Item::Phase(*phase));
                    let text = match phase {
                        Phase::Explore => "начат исследовательский чат по выбору направления",
                        Phase::Probe => "начато пробное тестирование",
                        Phase::Plan => "поиск границ знаний завершён, составляется план",
                        Phase::Teach => "план готов, начинается обучение",
                        Phase::Practice => "начата практика",
                        Phase::Exam => "начат экзамен",
                        Phase::Done => "обучение завершено",
                    };
                    s.journal.push((*at, text.to_string()));
                }
            }
            Event::Source { name, chars } => {
                s.items.push(Item::Source { name: name.clone(), chars: *chars });
                s.journal.push((*at, format!("прикреплён источник «{name}» ({} символов)", chars)));
            }
        }
    }
    // Old exploration sessions opened under the generic title: once the learner has
    // named what they want to study, use the first real user message as the title.
    if s.title == "Выбор темы" || s.title == "Choosing a topic" || s.title.trim().is_empty() {
        if let Some(first) = s.items.iter().find_map(|item| match item {
            Item::UserText(text) if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        }) {
            if let Some(title) = title_from_message(&first) {
                s.title = title;
            }
        }
    }
    // Timestamps are not stored per event, so use the file's modification time as "updated".
    s
}

/// First non-empty line of a message, shortened to a readable session title.
pub fn title_from_message(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let title: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().take(80).collect();
    (!title.is_empty()).then_some(title)
}

/// Ladders the probe can actually search.
pub fn validate_ladders(ladders: &[Ladder]) -> Result<(), String> {
    if ladders.is_empty() || ladders.len() > 6 {
        return Err("provide between 1 and 6 strands".into());
    }
    for l in ladders {
        if l.strand.trim().is_empty() {
            return Err("each strand needs a name".into());
        }
        if l.levels.len() < 2 || l.levels.len() > 12 || l.levels.iter().any(|s| s.trim().is_empty()) {
            return Err(format!("strand «{}» needs between 2 and 12 non-empty levels", l.strand));
        }
    }
    Ok(())
}

/// Filesystem-safe, readable directory name from a topic title.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.trim().chars() {
        let ok = ch.is_alphanumeric() && !ch.is_ascii_control() || ch == ' ' || ch == '-' || ch == '_';
        if !ok || ch == ' ' || ch == '-' {
            // Any run of separators becomes a single dash.
            if !out.is_empty() && !dash {
                out.push('-');
                dash = true;
            }
            continue;
        }
        dash = false;
        out.push(ch);
    }
    let trimmed: String = out.trim_matches('-').chars().take(64).collect();
    if trimmed.is_empty() { "topic".to_string() } else { trimmed }
}

// ---------------------------------------------------------------------------
// Markdown views
// ---------------------------------------------------------------------------

pub fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Explore => "выбор направления (исследовательский чат)",
        Phase::Probe => "проверка текущих знаний",
        Phase::Plan => "составление плана",
        Phase::Teach => "обучение",
        Phase::Practice => "практика",
        Phase::Exam => "экзамен",
        Phase::Done => "завершено (свободный чат)",
    }
}

/// Human-readable duration: `45 с`, `2 мин 05 с`, `1 ч 03 мин`.
pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} с")
    } else if secs < 3600 {
        format!("{} мин {:02} с", secs / 60, secs % 60)
    } else {
        format!("{} ч {:02} мин", secs / 3600, (secs % 3600) / 60)
    }
}

fn fmt_time(t: Option<DateTime<Utc>>) -> String {
    t.map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "-".into())
}

fn mermaid_id(id: &str) -> String {
    let s: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if s.is_empty() { "n".to_string() } else { s }
}

/// The plan as markdown: checkboxes plus a mermaid graph that Obsidian renders.
pub fn plan_markdown(s: &SessionState) -> String {
    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("title: {}\n", yaml_escape(&s.title)));
    md.push_str(&format!("created: {}\n", fmt_time(s.created)));
    md.push_str(&format!("phase: {}\n", serde_plain::phase(s.phase)));
    md.push_str("---\n\n");
    md.push_str(&format!("# {}\n\n", s.title));

    if !s.probe.ladders.is_empty() {
        md.push_str("## Границы знаний до начала обучения\n\n");
        md.push_str("Найдено бинарным поиском по лестнице уровней для каждой ветви.\n\n");
        md.push_str("| Ветвь | Что уже уверенно известно | Где знания заканчиваются |\n|---|---|---|\n");
        for (i, ladder) in s.probe.ladders.iter().enumerate() {
            let (held, edge) = s.probe.frontier(i);
            md.push_str(&format!(
                "| {} | {} | {} |\n",
                ladder.strand,
                held.as_deref().map(|h| format!("уровень {} — {h}", s.probe.progress[i].lo + 1)).unwrap_or_else(|| "ничего не подтверждено".into()),
                edge.as_deref().map(|e| format!("уровень {} — {e}", s.probe.progress[i].hi + 1)).unwrap_or_else(|| "пройдена вся лестница".into()),
            ));
        }
        md.push('\n');
    }

    if s.plan.nodes.is_empty() {
        md.push_str("## План\n\n_План ещё не составлен._\n");
        return md;
    }
    md.push_str("## План\n\n");
    for node in &s.plan.nodes {
        let mark = match node.status {
            NodeStatus::Done => "x",
            NodeStatus::NeedsReview => "!",
            _ => " ",
        };
        md.push_str(&format!("- [{mark}] **{}** `{}`\n", node.title, node.id));
        if !node.summary.is_empty() {
            md.push_str(&format!("  - {}\n", node.summary.replace('\n', " ")));
        }
    }
    md.push_str("\n### Зависимости\n\n```mermaid\ngraph TD\n");
    for node in &s.plan.nodes {
        md.push_str(&format!("  {}[\"{}\"]\n", mermaid_id(&node.id), node.title.replace('"', "'")));
    }
    for (from, to) in &s.plan.edges {
        md.push_str(&format!("  {} --> {}\n", mermaid_id(from), mermaid_id(to)));
    }
    md.push_str("```\n");
    md
}

/// Human-readable status: phase, progress, journal.
pub fn status_markdown(s: &SessionState) -> String {
    let mut md = String::new();
    let exam_score = s.exam.report.as_ref().map(|r| format!("{:.2}", r.score));
    md.push_str("---\n");
    md.push_str(&format!("title: {}\n", yaml_escape(&s.title)));
    md.push_str(&format!("phase: {}\n", serde_plain::phase(s.phase)));
    md.push_str(&format!("updated: {}\n", fmt_time(s.updated)));
    if let Some(cur) = s.plan.current() {
        md.push_str(&format!("current_node: {}\n", cur.id));
    }
    if let Some(score) = exam_score {
        md.push_str(&format!("exam_score: {}\n", score));
    }
    md.push_str("---\n\n");
    md.push_str(&format!("# Статус: {}\n\n", s.title));
    md.push_str(&format!("- Этап: {}\n", phase_label(s.phase)));
    md.push_str(&format!("- Обновлено: {}\n", fmt_time(s.updated)));
    if !s.plan.nodes.is_empty() {
        md.push_str(&format!("- Пройдено узлов: {} из {}\n", s.plan.done_count(), s.plan.nodes.len()));
        let review: Vec<&str> = s.plan.nodes.iter().filter(|n| n.status == NodeStatus::NeedsReview).map(|n| n.title.as_str()).collect();
        if !review.is_empty() {
            md.push_str(&format!("- Нужно повторить: {}\n", review.join(", ")));
        }
        if let Some(cur) = s.plan.current() {
            md.push_str(&format!("- Текущий узел: {}\n", cur.title));
        }
    }
    if !s.probe.ladders.is_empty() {
        md.push_str("- Границы знаний: найдены\n");
    }
    if let Some(r) = &s.exam.report {
        let passed = r.per_question.iter().filter(|v| v.passed).count();
        md.push_str(&format!(
            "- Последний экзамен: {}/{} ({:.0}%), время: {}\n",
            passed,
            r.per_question.len(),
            r.score * 100.0,
            format_duration(r.duration_secs)
        ));
    }
    let next = match s.phase {
        Phase::Explore => "обсудить направление и нажать «Начать изучение»",
        Phase::Probe => "ответить на вопросы проверочного теста",
        Phase::Plan => "дождаться плана",
        Phase::Teach => "продолжить обучение",
        Phase::Practice => "решать практические задачи или продолжить практику",
        Phase::Exam => "ответить на вопросы экзамена",
        Phase::Done => "спросить в чате «что дальше» или сдать экзамен",
    };
    md.push_str(&format!("- Следующий шаг: {next}\n"));
    md.push_str("\n## Журнал\n\n");
    if s.journal.is_empty() {
        md.push_str("- пока пусто\n");
    }
    for (when, text) in &s.journal {
        md.push_str(&format!("- {} — {text}\n", fmt_time(Some(*when))));
    }
    md
}

pub fn exam_markdown(s: &SessionState) -> String {
    let mut md = String::new();
    md.push_str(&format!("# Экзамен: {}\n\n", s.title));
    let report = s.exam.report.as_ref();
    md.push_str(&format!("Дата: {}\n\n", fmt_time(report.map(|r| r.finished))));
    if let Some(duration) = report.map(|r| r.duration_secs) {
        md.push_str(&format!("Длительность экзамена: {}\n\n", format_duration(duration)));
    }
    if let Some(r) = report {
        let passed = r.per_question.iter().filter(|v| v.passed).count();
        md.push_str(&format!("## Итог: {}/{} ({:.0}%)\n\n", passed, r.per_question.len(), r.score * 100.0));
        if !r.summary.is_empty() {
            md.push_str(&format!("{}\n\n", r.summary));
        }
        if !r.question_durations.is_empty() {
            md.push_str("| Вопрос | Время |\n|---|---|\n");
            for (i, secs) in r.question_durations.iter().enumerate() {
                md.push_str(&format!("| {} | {} |\n", i + 1, format_duration(*secs)));
            }
            md.push('\n');
        }
    }
    for (i, q) in s.exam.questions.iter().enumerate() {
        md.push_str(&format!("## Вопрос {}. {}\n\n", i + 1, q.question));
        if let Some(node) = &q.node_id {
            md.push_str(&format!("_Узел: `{node}`_\n\n"));
        }
        if let Some(duration) = q.duration_secs.or_else(|| report.and_then(|r| r.question_durations.get(i).copied())) {
            md.push_str(&format!("_Время: {}_\n\n", format_duration(duration)));
        }
        if let Some(a) = &q.answer {
            md.push_str(&format!("**Ответ:** {}\n\n", a.answer));
            if !a.reasoning.is_empty() {
                md.push_str(&format!("**Рассуждения:**\n\n{}\n\n", a.reasoning));
            }
            if let Some(c) = a.confidence {
                md.push_str(&format!("**Уверенность:** {c}%\n\n",));
            }
            if !a.attachments.is_empty() {
                md.push_str(&format!("**Вложения:** {}\n\n", a.attachments.join(", ")));
            }
        }
        if let Some(v) = &q.verdict {
            let mark = if v.passed { "✅ верно" } else { "❌ неверно" };
            md.push_str(&format!("**Оценка:** {mark}. {}\n\n", v.comment));
        }
    }
    md
}

pub fn write_markdown(dir: &Path, s: &SessionState) -> std::io::Result<()> {
    fs::write(dir.join("plan.md"), plan_markdown(s))?;
    fs::write(dir.join("status.md"), status_markdown(s))?;
    if s.exam.finished() {
        let stamp = s.exam.report.as_ref().map(|r| r.finished.format("%Y-%m-%d-%H%M%S").to_string()).unwrap_or_default();
        fs::write(dir.join(format!("exam-{stamp}.md")), exam_markdown(s))?;
    }
    Ok(())
}

fn yaml_escape(s: &str) -> String {
    if s.contains(':') || s.contains('#') || s.contains('"') || s.starts_with(' ') {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// Tiny helper so the phase can be written to YAML frontmatter without pulling serde_plain.
mod serde_plain {
    use crate::agent::tools::Phase;
    pub fn phase(p: Phase) -> &'static str {
        match p {
            Phase::Explore => "explore",
            Phase::Probe => "probe",
            Phase::Plan => "plan",
            Phase::Teach => "teach",
            Phase::Practice => "practice",
            Phase::Exam => "exam",
            Phase::Done => "done",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall { id: "c1".into(), name: name.into(), arguments: args }
    }

    #[test]
    fn bisection_takes_log_steps() {
        let mut p = StrandProgress::new(8);
        let seq = [true, true, false, true];
        let mut asked = vec![];
        while let Some(level) = p.next_level() {
            asked.push(level);
            let answer = seq[asked.len() - 1];
            if answer { p.lo = level as i32; } else { p.hi = level as i32; }
        }
        assert_eq!(asked, vec![3, 5, 6]);
        assert_eq!((p.lo, p.hi), (5, 6)); // held 0..=5, runs out at 6
    }

    fn rec(event: Event) -> Record {
        Record { at: Utc::now(), event }
    }

    #[test]
    fn replay_derives_plan_probe_and_pending_question() {
        let events: Vec<Record> = vec![
            rec(Event::Header { title: "Векторы".into(), created: Utc::now() }),
            rec(Event::Phase { phase: Phase::Probe }),
            rec(Event::Assistant { text: String::new(), tool_calls: vec![call(TOOL_SUBMIT_LADDERS, json!({"ladders": [{"strand": "Алгебра", "levels": ["a", "b", "c"]}]}))] }),
            rec(Event::Tool { call_id: "c1".into(), name: TOOL_SUBMIT_LADDERS.into(), result: json!({"ok": true}) }),
            rec(Event::Assistant { text: String::new(), tool_calls: vec![ToolCall { id: "q1".into(), name: TOOL_ASK_QUESTION.into(), arguments: json!({"question": "Q?", "kind": "free_text", "purpose": "probe", "strand": "Алгебра", "level": 1}) }] }),
        ];
        let s = derive(&events);
        assert_eq!(s.phase, Phase::Probe);
        assert_eq!(s.probe.next_target(), Some((0, 1)));
        assert!(s.pending.as_ref().map_or(false, |c| c.call.id == "q1"));
        assert_eq!(s.items.len(), 1); // the initial phase is not re-announced

        let mut events2 = events;
        events2.push(rec(Event::Tool { call_id: "q1".into(), name: TOOL_ASK_QUESTION.into(), result: json!({"answer": "x", "reasoning": "y"}) }));
        events2.push(rec(Event::Assistant { text: String::new(), tool_calls: vec![call(TOOL_PROBE_VERDICT, json!({"passed": false}))] }));
        events2.push(rec(Event::Tool { call_id: "c1".into(), name: TOOL_PROBE_VERDICT.into(), result: json!({"ok": true}) }));
        let s2 = derive(&events2);
        assert!(s2.pending.is_none());
        assert_eq!(s2.probe.progress[0].hi, 1);
        assert_eq!(s2.probe.next_target(), Some((0, 0)));
    }

    #[test]
    fn exam_skip_postpone_and_timing_are_derived() {
        let t0 = Utc::now();
        let rec_at = |secs: i64, event: Event| Record { at: t0 + chrono::Duration::seconds(secs), event };
        let ask = |id: &str, q: &str| Record {
            at: t0,
            event: Event::Assistant {
                text: String::new(),
                tool_calls: vec![ToolCall {
                    id: id.into(),
                    name: TOOL_ASK_QUESTION.into(),
                    arguments: json!({"question": q, "kind": "free_text", "purpose": "exam", "correct_answer": "A"}),
                }],
            },
        };
        let mut events = vec![
            rec_at(0, Event::Header { title: "T".into(), created: t0 }),
            rec_at(0, Event::Phase { phase: Phase::Exam }),
            rec_at(0, Event::Assistant {
                text: String::new(),
                tool_calls: vec![call(TOOL_EXAM_START, json!({"count": 2}))],
            }),
            rec_at(10, ask("q1", "Q1").event),
            rec_at(15, Event::Tool { call_id: "q1".into(), name: TOOL_ASK_QUESTION.into(), result: json!({"answer": "", "skipped": true}) }),
            rec_at(20, ask("q2", "Q2").event),
            rec_at(30, Event::Tool { call_id: "q2".into(), name: TOOL_ASK_QUESTION.into(), result: json!({"answer": "x", "reasoning": "r"}) }),
            rec_at(40, ask("q3", "Q3").event),
            rec_at(52, Event::Tool { call_id: "q3".into(), name: TOOL_ASK_QUESTION.into(), result: json!({"answer": "y", "reasoning": "s"}) }),
            rec_at(60, Event::Assistant {
                text: String::new(),
                tool_calls: vec![call(TOOL_EXAM_REPORT, json!({
                    "questions": [{"passed": true, "comment": "ok"}, {"passed": false, "comment": "no"}],
                    "summary": "summary"
                }))],
            }),
        ];
        events.push(rec_at(61, Event::Tool { call_id: "c1".into(), name: TOOL_EXAM_REPORT.into(), result: json!({"ok": true}) }));
        let s = derive(&events);
        let report = s.exam.report.as_ref().expect("report");
        assert_eq!(report.per_question.len(), 2);
        assert_eq!(report.question_texts, vec!["Q2".to_string(), "Q3".to_string()]);
        assert_eq!(report.question_durations, vec![10, 12]);
        assert_eq!(report.duration_secs, 60);
        assert_eq!(s.exam.questions.len(), 2);
        let skipped = s.items.iter().find_map(|i| match i {
            Item::Question(c) if c.call.id == "q1" => c.answer.clone(),
            _ => None,
        });
        assert!(skipped.is_some_and(|a| a.skipped));
    }

    #[test]
    fn generic_explore_title_becomes_first_user_message() {
        let now = Utc::now();
        let records = vec![
            rec(Event::Header { title: "Выбор темы".into(), created: now }),
            rec(Event::Phase { phase: Phase::Explore }),
            rec(Event::User { text: "The learner opened this research chat".into(), synthetic: true, attachments: vec![] }),
            rec(Event::User { text: "  Хочу разобраться в орфографии\nдля ЕГЭ  ".into(), synthetic: false, attachments: vec![] }),
        ];
        let s = derive(&records);
        assert_eq!(s.title, "Хочу разобраться в орфографии");
    }

    #[test]
    fn slug_keeps_cyrillic() {
        assert_eq!(slug("  Линейная алгебра: векторы? "), "Линейная-алгебра-векторы");
        assert_eq!(slug("///"), "topic");
    }

    #[test]
    fn plan_markdown_has_checkbox_and_mermaid() {
        let mut s = SessionState::default();
        s.title = "T".into();
        s.plan.nodes = vec![PlanNode { id: "a".into(), title: "A".into(), summary: "s".into(), status: NodeStatus::Done }, PlanNode { id: "b".into(), title: "B".into(), summary: String::new(), status: NodeStatus::Pending }];
        s.plan.edges.push(("a".into(), "b".into()));
        let md = plan_markdown(&s);
        assert!(md.contains("- [x] **A** `a`"));
        assert!(md.contains("a[\"A\"]"));
        assert!(md.contains("a --> b"));
    }
}
