//! The session screen: transcript with question cards, composer with dictation, plan panel.

use crate::agent::tools::{CorrectAnswer, QuestionKind};
use crate::agent::{Engine, Next};
use crate::config::Config;
use crate::llm::LlmClient;
use crate::lang::{tr, trf};
use crate::agent::Phase;
use crate::store::{Answer, Item, NodeStatus};
use futures::StreamExt;
use gpui::AnimationExt;
use gpui::{
    div, App, Context, CursorStyle, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled,
    Task, Window, prelude::FluentBuilder, relative, AppContext,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use super::markdown_view::{render, render_inline_text, render_text, MathCache};
use super::theme::Theme;
use super::widgets::{button, icon, icon_back, icon_chevron_down, icon_clock, icon_exam, icon_expand, icon_paperclip, icon_plan, icon_practice, icon_resume, icon_search_web, icon_send, icon_x, mic_button, tooltip, ButtonKind, Slider, TextField};

pub enum SessionEvent {
    Left,
    OpenSettings,
    Toast(String),
}

/// How many times a failed model request is retried automatically before
/// offering the manual "Try again" button.
const MAX_AUTO_RETRIES: u32 = 5;

/// Cancels the tokio task if the GPUI task that awaits it is dropped.
struct AbortOnDrop(Option<tokio::task::AbortHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

pub struct SessionView {
    pub engine: Engine,
    pub cfg: Config,
    composer: Entity<TextField>,
    answer: Entity<TextField>,
    reasoning: Entity<TextField>,
    slider: Entity<Slider>,
    /// Chosen option indices per question call id (kept after answering so the
    /// transcript shows what the learner picked without a separate answer line).
    selected: HashMap<String, Vec<usize>>,
    scroll: ScrollHandle,
    plan_scroll: ScrollHandle,
    follow: bool,
    /// Narrow window: the plan panel is hidden and the title truncates.
    narrow: bool,
    streaming: String,
    busy: bool,
    /// Automatic retries after a model request error were exhausted; show the manual retry button.
    retry_failed: bool,
    /// Error of the failed model request, shown above the retry button.
    retry_error: Option<String>,
    /// Current automatic retry attempt (1..=MAX_AUTO_RETRIES), 0 when not retrying.
    retry_attempt: u32,
    show_plan: bool,
    task: Option<Task<()>>,
    math: Arc<MathCache>,
    dictating: bool,
    partial: String,
    /// Which input dictated text goes to (set when its mic button is pressed).
    dictation_target: DictTarget,
    /// Call ids whose explanation block the learner collapsed.
    collapsed_explanations: std::collections::HashSet<String>,
    pub show_exam_prompt: bool,
    /// Files attached in the composer, sent with the next message.
    pending_files: Vec<std::path::PathBuf>,
    /// Files attached to the answer/reasoning form of the pending question.
    answer_files: Vec<std::path::PathBuf>,
    /// What the agent is doing right now (shown as a shimmering status line).
    activity: Activity,
    /// Focus target for copying selected transcript text.
    focus: FocusHandle,
    /// Context menu for selected material text (Copy / Ask a question).
    text_menu: Option<TextMenu>,
    /// Modal with a selected quote and a question for the LLM.
    ask_modal: Option<AskModal>,
    /// Window-space origin of this view, used to place in-view context menus at the cursor.
    root_origin: Rc<Cell<gpui::Point<gpui::Pixels>>>,
}

struct TextMenu {
    x: gpui::Pixels,
    y: gpui::Pixels,
    quote: String,
}

struct AskModal {
    quote: String,
    question: Entity<TextField>,
    answer: String,
    streaming: String,
    busy: bool,
    error: Option<String>,
    task: Option<Task<()>>,
}

/// The agent's current activity, shown under the transcript while it works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Thinking,
    WebSearch,
    ReadPage,
    SearchSources,
    SearchKnowledge,
}

impl Activity {
    fn label(&self) -> String {
        match self {
            Activity::Thinking => tr("Думаю…"),
            Activity::WebSearch => tr("Изучаю тему в вебе…"),
            Activity::ReadPage => tr("Читаю страницу…"),
            Activity::SearchSources => tr("Ищу в материалах сессии…"),
            Activity::SearchKnowledge => tr("Ищу в изученном ранее…"),
        }
    }

    fn from_call(name: &str) -> Activity {
        match name {
            crate::agent::tools::TOOL_READ_PAGE => Activity::ReadPage,
            crate::agent::tools::TOOL_SEARCH_SOURCES => Activity::SearchSources,
            crate::agent::tools::TOOL_SEARCH_KNOWLEDGE => Activity::SearchKnowledge,
            _ => Activity::WebSearch,
        }
    }
}

/// A status line with a stripe sweeping across the text: the label renders in a faint
/// colour and a brighter copy, clipped to a moving window, passes over it left to
/// right. On the light theme the stripe is dark; on the dark theme it is light.
pub(crate) fn activity_status(label: &str, theme: &Theme) -> gpui::AnyElement {
    let faint: gpui::Hsla = theme.ink_faint.into();
    let bright: gpui::Hsla = theme.ink.into();
    let base_text = label.to_string();
    let stripe_text = label.to_string();
    let font_size = tpx(13.);
    let line_height = tpx(18.);
    div()
        .id("activity")
        .flex()
        .items_center()
        .gap_2()
        .text_size(font_size)
        .line_height(line_height)
        .child(
            div()
                .relative()
                .child(div().text_color(faint).child(base_text))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .with_animation(
                            gpui::ElementId::Name("activity-stripe".into()),
                            gpui::Animation::new(std::time::Duration::from_millis(1900)).repeat_synced(),
                            move |el, t| {
                                // Paint the bright copy once and reveal it through a moving
                                // clip band. Unlike animating layout offsets, this only
                                // changes the content mask, so it stays smooth every frame.
                                let label = stripe_text.clone();
                                el.child(
                                    gpui::canvas(
                                        move |_bounds, window, _cx| {
                                            let run = gpui::TextRun {
                                                len: label.len(),
                                                font: gpui::Font {
                                                    family: super::theme::FONT.into(),
                                                    features: Default::default(),
                                                    fallbacks: Default::default(),
                                                    weight: gpui::FontWeight::NORMAL,
                                                    style: gpui::FontStyle::Normal,
                                                },
                                                color: bright,
                                                background_color: None,
                                                underline: None,
                                                strikethrough: None,
                                            };
                                            window.text_system().shape_line(label.clone().into(), font_size, &[run], None)
                                        },
                                        move |bounds, line, window, cx| {
                                            let band = bounds.size.width * 0.45;
                                            let travel = bounds.size.width + band;
                                            let x = bounds.origin.x - band + t * travel;
                                            let mask = gpui::ContentMask {
                                                bounds: gpui::Bounds::new(gpui::point(x, bounds.origin.y), gpui::size(band, bounds.size.height)),
                                            };
                                            let _ = window.with_content_mask(Some(mask), |window| {
                                                line.paint(bounds.origin, line_height, gpui::TextAlign::Left, None, window, cx)
                                            });
                                        },
                                    )
                                    .size_full(),
                                )
                            },
                        ),
                ),
        )
        .into_any_element()
}

/// Where dictated text is inserted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DictTarget {
    Composer,
    Answer,
    Reasoning,
}

fn tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime"))
}

impl EventEmitter<SessionEvent> for SessionView {}

impl SessionView {
    pub fn new(engine: Engine, cfg: Config, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let composer = cx.new(|cx| {
            let mut f = TextField::new(cx, "Напишите сообщение…").multi_line();
            f.on_submit = Some(Box::new({
                move |text, _window, cx| {
                    let text = text.to_string();
                    let _ = view.update(cx, |v, cx| v.submit_composer_text(text, cx));
                }
            }));
            f
        });
        let answer = cx.new(|cx| {
            let mut f = TextField::new(cx, "Напишите решение и/или ответ…").multi_line();
            f.submit_on_enter = false;
            f
        });
        let reasoning = cx.new(|cx| {
            let mut f = TextField::new(cx, "Как вы к этому пришли? Рассуждения…").multi_line();
            f.submit_on_enter = false;
            f
        });
        let slider = cx.new(|cx| {
            let mut s = Slider::new(cx);
            s.on_change = None;
            s
        });
        cx.observe(&composer, |_, _, cx| cx.notify()).detach();
        cx.observe(&answer, |_, _, cx| cx.notify()).detach();
        cx.observe(&reasoning, |_, _, cx| cx.notify()).detach();
        let math = cx.global::<super::MathGlobal>().0.clone();
        let focus = cx.focus_handle();
        math.selection.set_focus(focus.clone());
        Self {
            engine,
            cfg,
            composer,
            answer,
            reasoning,
            slider,
            selected: HashMap::new(),
            scroll: ScrollHandle::new(),
            plan_scroll: ScrollHandle::new(),
            follow: true,
            narrow: false,
            streaming: String::new(),
            busy: false,
            retry_failed: false,
            retry_error: None,
            retry_attempt: 0,
            show_plan: false,
            task: None,
            math,
            dictating: false,
            partial: String::new(),
            dictation_target: DictTarget::Composer,
            collapsed_explanations: std::collections::HashSet::new(),
            show_exam_prompt: false,
            pending_files: Vec::new(),
            answer_files: Vec::new(),
            activity: Activity::Thinking,
            focus,
            text_menu: None,
            ask_modal: None,
            root_origin: Rc::new(Cell::new(gpui::point(gpui::px(0.), gpui::px(0.)))),
        }
    }

    /// Settings may have changed providers, models or the language.
    pub fn refresh_config(&mut self, cx: &mut Context<Self>) {
        self.cfg = cx.global::<super::ConfigGlobal>().0.borrow().clone();
        cx.notify();
    }

    fn theme(&self, cx: &App) -> Theme {
        cx.global::<super::ThemeGlobal>().0.clone()
    }

    /// Show an error as a transient push notification.
    fn report_error(&mut self, message: String, cx: &mut Context<Self>) {
        cx.emit(SessionEvent::Toast(message));
        cx.notify();
    }

    fn handle_view_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let ctrl = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
        match event.keystroke.key.as_str() {
            "c" | "C" if ctrl => {
                if self.math.selection.copy_selected(cx) {
                    window.prevent_default();
                }
            }
            "escape" => {
                if self.ask_modal.is_some() {
                    self.close_ask_modal(cx);
                } else if self.text_menu.is_some() {
                    self.text_menu = None;
                    cx.notify();
                } else {
                    self.math.selection.clear(cx);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn open_text_menu(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        if self.ask_modal.is_some() {
            return;
        }
        let Some(quote) = self.math.selection.selected_text() else {
            self.text_menu = None;
            cx.notify();
            return;
        };
        let origin = self.root_origin.get();
        let x = (position.x - origin.x).max(gpui::px(0.));
        let y = (position.y - origin.y).max(gpui::px(0.));
        self.text_menu = Some(TextMenu { x, y, quote });
        cx.notify();
    }

    fn open_ask_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.text_menu.take() else { return };
        let quote = menu.quote;
        let view = cx.weak_entity();
        let view_esc = cx.weak_entity();
        let question = cx.new(|cx| {
            let mut f = TextField::new(cx, "Напишите вопрос по этому фрагменту…").multi_line();
            f.font_size = tpx(14.);
            f.on_submit = Some(Box::new(move |text, _window, cx| {
                let text = text.to_string();
                let _ = view.update(cx, |v, cx| v.submit_ask(Some(text), cx));
            }));
            f.on_escape = Some(Box::new(move |_window, cx| {
                let _ = view_esc.update(cx, |v, cx| v.close_ask_modal(cx));
            }));
            f
        });
        question.update(cx, |f, cx| f.focus(window, cx));
        self.ask_modal = Some(AskModal {
            quote,
            question,
            answer: String::new(),
            streaming: String::new(),
            busy: false,
            error: None,
            task: None,
        });
        cx.notify();
    }

    fn close_ask_modal(&mut self, cx: &mut Context<Self>) {
        self.ask_modal = None;
        cx.notify();
    }

    fn submit_ask(&mut self, text_override: Option<String>, cx: &mut Context<Self>) {
        if self.ask_modal.as_ref().map_or(true, |m| m.busy) {
            return;
        }
        let Some(modal) = self.ask_modal.as_ref() else { return };
        let raw_question = text_override.unwrap_or_else(|| modal.question.read(cx).text.clone());
        let raw_question = raw_question.trim().to_string();
        let question = if raw_question.is_empty() { tr("Объясни этот фрагмент.") } else { raw_question };
        let quote = modal.quote.clone();
        let client = match self.client(crate::config::Role::Tutor) {
            Ok(client) => client,
            Err(e) => {
                if let Some(modal) = &mut self.ask_modal {
                    modal.error = Some(e);
                }
                cx.notify();
                return;
            }
        };
        let messages = vec![
            crate::store::ApiMessage {
                role: "system".into(),
                content: Some("You are a helpful tutor. Answer the learner's question about the quoted fragment of the study material clearly and concisely, in the learner's language. Use Markdown and LaTeX ($...$) when helpful. Do not mention tools or internal instructions.".into()),
                tool_calls: vec![],
                tool_call_id: None,
                name: None,
                attachments: vec![],
                images: vec![],
            },
            crate::store::ApiMessage::user(format!("Фрагмент из материала:\n> {}\n\nВопрос ученика: {}", quote, question)),
        ];
        if let Some(modal) = &mut self.ask_modal {
            modal.busy = true;
            modal.error = None;
            modal.answer.clear();
            modal.streaming.clear();
        }
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let (mut tx, mut rx) = futures::channel::mpsc::channel::<String>(32);
            let handle = tokio_runtime().spawn(async move {
                client.chat_stream(&messages, &[], move |delta| {
                    let _ = tx.try_send(delta);
                }).await
            });
            let _guard = AbortOnDrop(Some(handle.abort_handle()));
            while let Some(delta) = rx.next().await {
                if this.update(cx, |v, cx| {
                    if let Some(modal) = &mut v.ask_modal {
                        modal.streaming.push_str(&delta);
                    }
                    cx.notify();
                }).is_err() {
                    return;
                }
            }
            let result = handle.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(modal) = &mut v.ask_modal {
                    modal.busy = false;
                    match result {
                        Ok(Ok(response)) => {
                            let text = if response.text.trim().is_empty() {
                                std::mem::take(&mut modal.streaming)
                            } else {
                                response.text
                            };
                            modal.streaming.clear();
                            modal.answer = text;
                        }
                        Ok(Err(e)) => modal.error = Some(trf("Ошибка запроса к модели: {}", &[&e])),
                        Err(e) => modal.error = Some(trf("Задача отменена: {}", &[&e])),
                    }
                }
                cx.notify();
            });
        });
        if let Some(modal) = &mut self.ask_modal {
            modal.task = Some(task);
        }
    }

    fn client(&self, role: crate::config::Role) -> Result<LlmClient, String> {
        let (provider, model) = self.cfg.model_for(role).ok_or(tr("Модель не настроена: добавьте провайдера в настройках."))?;
        LlmClient::new(provider, &model.id).map_err(|e| e.to_string())
    }

    // -- model loop ---------------------------------------------------------

    /// Start (or continue) the tutor's turn until the learner's input is needed.
    pub fn run(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let role = if self.engine.state.phase == Phase::Exam { crate::config::Role::Exam } else { crate::config::Role::Tutor };
        let client = match self.client(role) {
            Ok(c) => c,
            Err(e) => {
                self.report_error(e, cx);
                return;
            }
        };
        match self.engine.prepare_run() {
            Ok(Next::Continue) => {}
            Ok(_) => {
                self.retry_failed = false;
                self.retry_error = None;
                self.retry_attempt = 0;
                cx.notify();
                return;
            }
            Err(e) => {
                self.report_error(e, cx);
                return;
            }
        }
        self.busy = true;
        self.retry_failed = false;
        self.retry_error = None;
        self.retry_attempt = 0;
        self.streaming.clear();
        self.activity = Activity::Thinking;
        self.follow = true;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let mut steps = 0u32;
            loop {
                // Retry a failed request automatically a few times before asking the learner.
                let mut retries = 0u32;
                let response = loop {
                    let Ok((messages, tools)) = this.update(cx, |v, _| v.engine.build_request()) else { return };
                    let (mut tx, mut rx) = futures::channel::mpsc::channel::<String>(16);
                    let request = client.clone();
                    let handle = tokio_runtime().spawn(async move {
                        let result = request.chat_stream(&messages, &tools, move |delta| {
                            let _ = tx.try_send(delta);
                        }).await;
                        result
                    });
                    let _guard = AbortOnDrop(Some(handle.abort_handle()));
                    while let Some(delta) = rx.next().await {
                        let Ok(_) = this.update(cx, |v, cx| {
                            v.streaming.push_str(&delta);
                            v.follow = true;
                            cx.notify();
                        }) else { return };
                    }
                    match handle.await {
                        Ok(Ok(response)) => break response,
                        Ok(Err(e)) => {
                            if retries < MAX_AUTO_RETRIES {
                                retries += 1;
                                let Ok(_) = this.update(cx, |v, cx| {
                                    v.streaming.clear();
                                    v.retry_attempt = retries;
                                    v.activity = Activity::Thinking;
                                    cx.notify();
                                }) else { return };
                                let delay = std::time::Duration::from_millis(1_000 * retries as u64);
                                cx.background_executor().timer(delay).await;
                                continue;
                            }
                            this.update(cx, |v, cx| {
                                v.busy = false;
                                v.streaming.clear();
                                v.retry_attempt = 0;
                                v.retry_failed = true;
                                v.retry_error = Some(trf("Ошибка запроса к модели: {}", &[&e]));
                                cx.notify();
                            }).ok();
                            return;
                        }
                        Err(e) => {
                            this.update(cx, |v, cx| {
                                v.busy = false;
                                v.streaming.clear();
                                v.retry_attempt = 0;
                                v.report_error(trf("Задача отменена: {}", &[&e]), cx);
                            }).ok();
                            return;
                        }
                    }
                };
                let Ok(applied) = this.update(cx, |v, cx| {
                    v.streaming.clear();
                    v.retry_attempt = 0;
                    let applied = v.engine.apply_response(response.clone()).unwrap_or_else(|e| crate::agent::Applied { next: Next::Idle, error: Some(e), pending_calls: Vec::new() });
                    if let Some(err) = &applied.error {
                        log::warn!("tool: {err}");
                    }
                    v.reset_answer_form(cx);
                    v.follow = true;
                    cx.notify();
                    applied
                }) else { return };
                steps += 1;
                // Research tools (web search, page reads, RAG) run off the UI thread,
                // one at a time so the status line can name each step.
                let applied = if applied.pending_calls.is_empty() {
                    applied
                } else {
                    let calls = applied.pending_calls.clone();
                    let mut results: Vec<(String, serde_json::Value)> = Vec::new();
                    for call in calls.clone() {
                        let call_id = call.id.clone();
                        let dir = this.update(cx, |v, _| v.engine.dir.clone()).unwrap_or_default();
                        let activity = Activity::from_call(&call.name);
                        this.update(cx, |v, cx| {
                            v.activity = activity;
                            cx.notify();
                        }).ok();
                        let handle = tokio_runtime().spawn(async move { crate::agent::Engine::execute_research_call(&call, &dir).await });
                        match handle.await {
                            Ok(result) => results.push(result),
                            Err(e) => results.push((call_id.clone(), serde_json::json!({ "error": format!("research failed: {e}") }))),
                        }
                    }
                    let research_errors: Vec<String> = calls
                        .iter()
                        .filter_map(|call| {
                            results
                                .iter()
                                .find(|(id, _)| id == &call.id)
                                .and_then(|(_, value)| value.get("error").and_then(|e| e.as_str()))
                                .map(|err| research_error_label(&call.name, err))
                        })
                        .collect();
                    match this.update(cx, |v, cx| {
                        v.activity = Activity::Thinking;
                        if let Some(err) = research_errors.first() {
                            v.report_error(err.clone(), cx);
                        }
                        let applied = v.engine.complete_calls(results).unwrap_or_else(|e| crate::agent::Applied { next: Next::Idle, error: Some(e), pending_calls: Vec::new() });
                        if let Some(err) = &applied.error {
                            log::warn!("research: {err}");
                        }
                        v.follow = true;
                        cx.notify();
                        applied
                    }) {
                        Ok(applied) => applied,
                        Err(_) => return,
                    }
                };
                match applied.next {
                    Next::Continue if steps < crate::agent::MAX_STEPS => continue,
                    _ => break,
                }
            }
            this.update(cx, |v, cx| {
                v.busy = false;
                v.retry_attempt = 0;
                cx.notify();
            }).ok();
        });
        self.task = Some(task);
    }

    /// Retry the model request after a failure or when a reopened session ended with
    /// an answered question but no model reply.
    fn retry_request(&mut self, cx: &mut Context<Self>) {
        self.run(cx);
    }

    fn show_retry(&self) -> bool {
        !self.busy
            && self.engine.state.pending.is_none()
            && (self.retry_failed || self.engine.awaiting_model_after_answer())
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = self.task.take() {
            drop(task);
        }
        self.busy = false;
        self.retry_attempt = 0;
        self.streaming.clear();
        cx.notify();
    }

    /// Clear the answer widgets after a question was answered.
    fn reset_answer_form(&mut self, cx: &mut Context<Self>) {
        if self.engine.state.pending.is_none() {
            self.answer.update(cx, |f, cx| f.clear(cx));
            self.reasoning.update(cx, |f, cx| f.clear(cx));
            self.answer_files.clear();
            self.partial.clear();
        }
    }

    pub fn submit_composer(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text.clone();
        self.submit_composer_text(text, cx);
    }

    pub fn submit_composer_text(&mut self, text: String, cx: &mut Context<Self>) {
        if self.busy || self.engine.state.pending.is_some() {
            return;
        }
        let text = text.trim().to_string();
        let files = std::mem::take(&mut self.pending_files);
        if text.is_empty() && files.is_empty() {
            return;
        }
        // Documents are extracted right away; images ride along with the message.
        let mut images: Vec<String> = Vec::new();
        for path in &files {
            match self.engine.ingest_file(path) {
                Ok(crate::agent::Ingested::Image { name }) => images.push(name),
                Ok(_) => {}
                Err(e) => self.report_error(trf("Не удалось обработать файл: {}", &[&e]), cx),
            }
        }
        if !text.is_empty() || !images.is_empty() {
            let shown = if text.is_empty() { format!("📎 {}", images.join(", ")) } else { text };
            if let Err(e) = self.engine.send_user_text_with(&shown, &images) {
                self.report_error(e, cx);
                return;
            }
        }
        // The clear must not run while the field is still handling the Enter key
        // (on_submit fires during the field's own update) — defer it to the next tick.
        let composer = self.composer.clone();
        cx.spawn(async move |_, cx| {
            composer.update(cx, |f, cx| f.clear(cx));
        })
        .detach();
        self.follow = true;
        self.run(cx);
    }

    fn submit_answer(&mut self, dont_know: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(args) = self.engine.pending_args() else { return };
        let args = match args {
            Ok(a) => a,
            Err(e) => {
                self.report_error(trf("Вопрос некорректен: {}", &[&e]), cx);
                return;
            }
        };
        let call_id = self.engine.state.pending.as_ref().map(|c| c.call.id.clone()).unwrap_or_default();
        let single = self.answer.read(cx).text.trim().to_string();
        let reasoning_input = self.reasoning.read(cx).text.trim().to_string();
        let (answer, correct, reasoning) = if dont_know {
            let reasoning = if args.kind == QuestionKind::FreeText { single } else { reasoning_input };
            (String::new(), if args.kind == QuestionKind::Choice { Some(false) } else { None }, reasoning)
        } else {
            match args.kind {
                QuestionKind::Choice => {
                    let mut picked = self.selected.get(&call_id).cloned().unwrap_or_default();
                    if picked.is_empty() {
                        return;
                    }
                    picked.sort_unstable();
                    let text = picked.iter().map(|i| format!("{}. {}", letter(*i), args.options[*i])).collect::<Vec<_>>().join("; ");
                    let correct = match args.correct_choice() {
                        Some(mut want) => {
                            want.sort_unstable();
                            Some(want == picked)
                        }
                        None => None,
                    };
                    (text, correct, reasoning_input)
                }
                QuestionKind::FreeText => {
                    if single.is_empty() {
                        return;
                    }
                    (single.clone(), None, single)
                }
            }
        };
        let files = std::mem::take(&mut self.answer_files);
        let (attachments, file_events, file_errors) = if !dont_know && !files.is_empty() {
            self.engine.prepare_answer_files(&files)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        for err in file_errors {
            self.report_error(trf("Не удалось обработать файл: {}", &[&err]), cx);
        }
        let confidence = if args.ask_confidence && !dont_know { Some(self.slider.read(cx).value) } else { None };
        let answer = Answer { answer, reasoning, confidence, correct, dont_know, attachments, skipped: false };
        if let Err(e) = self.engine.answer_pending_with_events(answer, file_events) {
            self.report_error(e, cx);
            return;
        }
        self.answer.update(cx, |f, cx| f.clear(cx));
        self.reasoning.update(cx, |f, cx| f.clear(cx));
        self.answer_files.clear();
        self.partial.clear();
        self.run(cx);
    }

    /// Postpone the current exam question; it will be asked again after the rest.
    fn skip_question(&mut self, cx: &mut Context<Self>) {
        let call_id = self.engine.state.pending.as_ref().map(|c| c.call.id.clone()).unwrap_or_default();
        if let Err(e) = self.engine.skip_pending() {
            self.report_error(e, cx);
            return;
        }
        self.selected.remove(&call_id);
        self.answer.update(cx, |f, cx| f.clear(cx));
        self.reasoning.update(cx, |f, cx| f.clear(cx));
        self.answer_files.clear();
        self.run(cx);
    }

    /// Pick files to attach to the current answer/reasoning form.
    fn attach_answer_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(list))) = paths.await else { return };
            let _ = this.update(cx, |v, cx| {
                v.answer_files.extend(list);
                cx.notify();
            });
        })
        .detach();
    }

    /// Start (or continue) a practice round with the configured number of tasks.
    pub fn start_practice(&mut self, cx: &mut Context<Self>) {
        let count = self.cfg.tutor.practice_questions.max(1) as usize;
        match self.engine.start_practice(count) {
            Ok(()) => self.run(cx),
            Err(e) => self.report_error(e, cx),
        }
        cx.notify();
    }

    fn toggle_option(&mut self, call_id: &str, index: usize, cx: &mut Context<Self>) {
        let picked = self.selected.entry(call_id.to_string()).or_default();
        if let Some(pos) = picked.iter().position(|i| *i == index) {
            picked.remove(pos);
        } else {
            picked.push(index);
        }
        cx.notify();
    }

    /// Options chosen for a question: from the live map, or parsed back from the
    /// stored answer after reopening a session.
    fn selected_for(&self, card: &crate::store::QuestionCard, option_count: usize) -> Vec<usize> {
        if let Some(picked) = self.selected.get(&card.call.id) {
            return picked.clone();
        }
        let Some(answer) = &card.answer else { return Vec::new() };
        let mut out = Vec::new();
        for part in answer.answer.split("; ") {
            let part = part.trim_start();
            let mut chars = part.chars();
            let (Some(letter), Some('.')) = (chars.next(), chars.next()) else { continue };
            let index = (letter as u32).saturating_sub('A' as u32) as usize;
            if letter.is_ascii_uppercase() && index < option_count && !out.contains(&index) {
                out.push(index);
            }
        }
        out
    }

    pub fn start_exam(&mut self, cx: &mut Context<Self>) {
        match self.engine.start_exam() {
            Ok(()) => {
                self.show_exam_prompt = false;
                self.run(cx);
            }
            Err(e) => self.report_error(e, cx),
        }
        cx.notify();
    }

    /// Leave the explore chat and start the probe for the chosen direction. Any text
    /// sitting in the composer becomes the focus description.
    pub fn begin_learning(&mut self, cx: &mut Context<Self>) {
        let focus = self.composer.read(cx).text.clone();
        if !focus.trim().is_empty() {
            let _ = self.engine.send_user_text(&focus);
            self.composer.update(cx, |f, cx| f.set_text("", cx));
        }
        match self.engine.begin_learning(&focus) {
            Ok(()) => self.run(cx),
            Err(e) => self.report_error(e, cx),
        }
        cx.notify();
    }

    /// Pick files to attach; they are queued as chips and sent with the next message.
    pub fn attach_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(list))) = paths.await else { return };
            let _ = this.update(cx, |v, cx| {
                v.pending_files.extend(list);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn abort_exam(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.engine.abort_exam() {
            self.report_error(e, cx);
        }
        cx.notify();
    }

    /// Continue a resumed session (the model picks up where the transcript ended).
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.run(cx);
    }

    // -- dictation ----------------------------------------------------------

    pub fn dictation_active(&self) -> bool {
        self.dictating
    }

    pub fn set_dictating(&mut self, on: bool, cx: &mut Context<Self>) {
        self.dictating = on;
        if !on {
            self.partial.clear();
        }
        cx.notify();
    }

    /// Insert dictated text into the field whose mic button started the recording.
    pub fn dictation_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let target = match self.dictation_target {
            DictTarget::Reasoning => self.reasoning.clone(),
            DictTarget::Answer => self.answer.clone(),
            DictTarget::Composer => self.composer.clone(),
        };
        target.update(cx, |f, cx| {
            if !f.text.is_empty() && !f.text.ends_with(' ') {
                f.text.push(' ');
            }
            f.text.push_str(text);
            f.set_text(&f.text.clone(), cx);
            cx.notify();
        });
    }

    pub fn dictation_partial(&mut self, text: &str, cx: &mut Context<Self>) {
        self.partial = text.to_string();
        cx.notify();
    }

    // -- rendering ----------------------------------------------------------

    fn phase_label(&self) -> String {
        match self.engine.state.phase {
            Phase::Explore => tr("Выбор направления"),
            Phase::Probe => tr("Проверка текущих знаний"),
            Phase::Plan => tr("Составление плана"),
            Phase::Teach => tr("Обучение"),
            Phase::Practice => tr("Практика"),
            Phase::Exam => tr("Экзамен"),
            Phase::Done => tr("Материал пройден"),
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        let s = &self.engine.state;
        let done = s.plan.done_count();
        let total = s.plan.nodes.len();
        let in_exam = s.phase == Phase::Exam;
        // Two rows: title+badge first, actions below. The actions wrap, so a narrow
        // column never crams buttons over the title (flex items with basis 0 do not
        // trigger line wrapping, so the split has to be structural).
        div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(theme.line)
            .px_6()
            .py_3()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("back")
                            .px_2()
                            .py_1()
                            .rounded(Theme::radius_sm())
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme.ink_dim)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionEvent::Left)))
                            .child(icon(icon_back(), theme.ink_dim, spx(18.))),
                    )
                    .child(div().flex_1().min_w_0().text_size(tpx(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).text_ellipsis().child(s.title.clone()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2()
                            .py(spx(3.))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.line2)
                            .text_size(tpx(12.))
                            .text_color(theme.ink_dim)
                            .child(self.phase_label().to_string()),
                    )
                    .child(
                        div()
                            .id("plan-toggle-icon")
                            .size(spx(32.))
                            .flex_shrink_0()
                            .rounded(Theme::radius_sm())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .when(self.show_plan, |d| d.bg(theme.paper2).text_color(theme.ink))
                            .when(!self.show_plan, |d| d.text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)))
                            .tooltip(tooltip(tr("План")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_plan = !this.show_plan;
                                cx.notify();
                            }))
                            .child(icon(icon_plan(), if self.show_plan { theme.ink } else { theme.ink_dim }, spx(17.))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(tpx(13.))
                            .text_color(theme.ink_faint)
                            .when(total > 0, |d| d.child(trf("{} / {} узлов", &[&done, &total]))),
                    )
                    .when(s.phase == Phase::Explore, |d| {
                        d.child(
                            button("begin-learning", &theme, ButtonKind::Primary)
                                .flex_shrink_0()
                                .on_click(cx.listener(|this, _, _, cx| this.begin_learning(cx)))
                                .child(icon(icon_resume(), theme.accent_ink, spx(15.)))
                                .child(tr("Начать изучение")),
                        )
                    })
                    .when(in_exam, |d| {
                        d.child(button("exam-abort", &theme, ButtonKind::Danger).flex_shrink_0().on_click(cx.listener(|this, _, _, cx| this.abort_exam(cx))).child(tr("Прервать экзамен")))
                    }),
            )
            .when(total > 0, |d| {
                d.child(
                    div().w_full().h(spx(3.)).rounded_full().bg(theme.line).child(
                        div().h(spx(3.)).rounded_full().bg(theme.accent).w(relative(done as f32 / total.max(1) as f32)),
                    ),
                )
            })
    }

    fn render_plan_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        let s = &self.engine.state;
        let done = s.plan.done_count();
        let mut nodes: Vec<gpui::AnyElement> = Vec::new();
        for node in &s.plan.nodes {
            let (mark, color) = match node.status {
                NodeStatus::Done => ("✓", theme.ok),
                NodeStatus::Current => ("▶", theme.ink),
                NodeStatus::NeedsReview => ("!", theme.warn),
                NodeStatus::Pending => ("○", theme.ink_faint),
            };
            nodes.push(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .py(spx(6.))
                    .px_2()
                    .rounded(Theme::radius_sm())
                    .when(node.status == NodeStatus::Current, |d| d.bg(theme.paper2))
                    .child(div().flex_shrink_0().w(spx(14.)).text_size(tpx(12.)).text_color(color).child(mark.to_string()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .text_size(tpx(13.5))
                            .line_height(tpx(19.))
                            .text_color(if node.status == NodeStatus::Pending { theme.ink_dim } else { theme.ink })
                            .font_weight(if node.status == NodeStatus::Current { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                            .child(div().flex().flex_wrap().children(inline_words(&node.title, 13.5, &theme, &self.math, cx)))
                            .when(!node.summary.is_empty(), |d| d.child(div().flex().flex_wrap().children(inline_words(&node.summary, 12., &theme, &self.math, cx)))),
                    )
                    .into_any_element(),
            );
        }
        let mut strands: Vec<gpui::AnyElement> = Vec::new();
        for (i, ladder) in s.probe.ladders.iter().enumerate() {
            let (held, edge) = s.probe.frontier(i);
            let resolved = s.probe.progress[i].resolved();
            strands.push(
                div()
                    .py(spx(5.))
                    .flex()
                    .flex_col()
                    .gap(spx(2.))
                    .text_size(tpx(12.5))
                    .line_height(tpx(17.))
                    .child(div().flex().flex_wrap().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.ink).children(inline_words(&ladder.strand, 12.5, &theme, &self.math, cx)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .text_color(theme.ink_dim)
                            .child(div().child(tr("Знает: ")))
                            .children(inline_words(held.as_deref().unwrap_or("—"), 12.5, &theme, &self.math, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .text_color(theme.ink_faint)
                            .when(resolved && edge.is_some(), |d| d.child(div().child(tr("Граница: "))))
                            .children(match (resolved, edge.as_deref()) {
                                (true, Some(edge)) => inline_words(edge, 12.5, &theme, &self.math, cx),
                                (true, None) => vec![div().child(tr("Вся лестница пройдена")).into_any_element()],
                                (false, _) => vec![div().child(tr("Измеряется…")).into_any_element()],
                            }),
                    )
                    .into_any_element(),
            );
        }
        div()
            .id("plan-panel")
            .w(Theme::sidebar_width())
            .flex_shrink_0()
            .overflow_y_scroll()
            .track_scroll(&self.plan_scroll)
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_size(tpx(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink_faint).child(tr("ПЛАН")))
            .when(nodes.is_empty(), |d| d.child(div().text_size(tpx(13.)).text_color(theme.ink_faint).child(tr("План появится после проверки знаний."))))
            .children(nodes)
            .when(!strands.is_empty(), |d| {
                d.child(div().mt_4().text_size(tpx(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink_faint).child(tr("ГРАНИЦЫ ЗНАНИЙ")))
                    .children(strands)
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(s.phase != Phase::Exam, |d| {
                        let practice_label = if s.phase == Phase::Practice { tr("Продолжить практику") } else { tr("Практика") };
                        let practice_tip = if s.phase == Phase::Practice {
                            trf("Решить ещё {} задач", &[&self.cfg.tutor.practice_questions.max(1)])
                        } else {
                            trf("Режим практики: {} задач с подсказками", &[&self.cfg.tutor.practice_questions.max(1)])
                        };
                        d.child(
                            button("practice-panel", &theme, ButtonKind::Outline)
                                .w_full()
                                .tooltip(tooltip(practice_tip))
                                .on_click(cx.listener(|this, _, _, cx| this.start_practice(cx)))
                                .child(icon(icon_practice(), theme.ink, spx(15.)))
                                .child(practice_label),
                        )
                    })
                    .when(s.phase != Phase::Exam && done > 0, |d| {
                        d.child(
                            button("exam-panel", &theme, ButtonKind::Primary)
                                .w_full()
                                .tooltip(tooltip(tr("Начать экзамен: результаты и оценка в конце")))
                                .on_click(cx.listener(|this, _, _, cx| this.start_exam(cx)))
                                .child(icon(icon_exam(), theme.accent_ink, spx(15.)))
                                .child(tr("Экзамен")),
                        )
                    })
                    .when(s.phase == Phase::Exam, |d| {
                        d.child(
                            button("exam-abort-panel", &theme, ButtonKind::Danger)
                                .w_full()
                                .tooltip(tooltip(tr("Прервать экзамен и вернуться к обучению")))
                                .on_click(cx.listener(|this, _, _, cx| this.abort_exam(cx)))
                                .child(tr("Прервать экзамен")),
                        )
                    })
                    .child(
                        div()
                            .id("open-folder")
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(12.))
                            .text_color(theme.ink_dim)
                            .hover(|st| st.text_color(theme.ink))
                            .on_click(cx.listener(|this, _, _, cx| cx.open_url(&format!("file://{}", this.engine.dir.display()))))
                            .child(tr("Открыть папку сессии")),
                    ),
            )
    }

    fn render_question(&self, card: &crate::store::QuestionCard, index: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme(cx);
        let is_pending = card.answer.is_none() && self.engine.state.pending.as_ref().is_some_and(|p| p.call.id == card.call.id);
        let args = crate::agent::tools::QuestionArgs::parse(&card.call.arguments, None).ok();
        let purpose = args.as_ref().map(|a| a.purpose);
        let purpose_label = match purpose {
            Some(crate::agent::tools::Purpose::Probe) => tr("Вопрос на проверку знаний"),
            Some(crate::agent::tools::Purpose::Predict) => tr("Предскажите"),
            Some(crate::agent::tools::Purpose::Check) => tr("Проверка понимания"),
            Some(crate::agent::tools::Purpose::Exam) => tr("Вопрос экзамена"),
            Some(crate::agent::tools::Purpose::Practice) => tr("Практика"),
            _ => tr("Вопрос"),
        };
        let is_choice = args.as_ref().is_some_and(|a| a.kind == QuestionKind::Choice);
        let mut body: Vec<gpui::AnyElement> = Vec::new();
        body.push(
            div()
                .text_size(tpx(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink_faint)
                .child(purpose_label.to_string())
                .into_any_element(),
        );
        if let Some(a) = &args {
            body.push(div().mt_1().w_full().flex().flex_col().children(render_text(&a.question, 16., &theme, &self.math, cx)).into_any_element());
            if a.kind == QuestionKind::Choice {
                let selected_indices = self.selected_for(card, a.options.len());
                let correct_indices = a.correct_choice().unwrap_or_default();
                let reveal = matches!(
                    purpose,
                    Some(crate::agent::tools::Purpose::Check)
                        | Some(crate::agent::tools::Purpose::Predict)
                        | Some(crate::agent::tools::Purpose::Clarify)
                ) || (purpose == Some(crate::agent::tools::Purpose::Exam) && self.engine.state.exam.finished());
                let mark_correct = reveal && card.answer.as_ref().is_some_and(|answer| answer.dont_know || answer.correct == Some(false));
                let mut options: Vec<gpui::AnyElement> = Vec::new();
                for (i, option) in a.options.iter().enumerate() {
                    let selected = selected_indices.contains(&i);
                    let correct = mark_correct && correct_indices.contains(&i);
                    let border = if correct { theme.ok } else if selected { theme.ink } else { theme.line2 };
                    let bg = if correct { theme.ok.opacity(0.08) } else if selected { theme.paper2 } else { theme.card };
                    let card_id = card.call.id.clone();
                    options.push(
                        div()
                            .id(gpui::ElementId::Name(format!("opt-{index}-{i}").into()))
                            .w_full()
                            .mt_2()
                            .px_3()
                            .py_2()
                            .rounded(Theme::radius_sm())
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .cursor(if is_pending { CursorStyle::PointingHand } else { CursorStyle::Arrow })
                            .when(is_pending, |d| d.hover(|st| st.bg(theme.paper2)))
                            .flex()
                            .items_start()
                            .gap_2()
                            .text_size(tpx(14.5))
                            .line_height(tpx(20.))
                            .text_color(if correct { theme.ok } else { theme.ink })
                            .when(is_pending, |d| d.on_click(cx.listener(move |this, _, _, cx| this.toggle_option(&card_id, i, cx))))
                            .child(div().flex_shrink_0().font_weight(gpui::FontWeight::SEMIBOLD).text_color(if correct { theme.ok } else { theme.ink_dim }).child(letter(i)))
                            .child(div().flex_1().min_w_0().flex().flex_wrap().items_center().children(inline_words(option, 14.5, &theme, &self.math, cx)))
                            .when(selected || correct, |d| {
                                d.child(div().flex_shrink_0().text_size(tpx(13.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(if correct { theme.ok } else { theme.ink_dim }).child("✓"))
                            })
                            .into_any_element(),
                    );
                }
                body.push(div().w_full().flex().flex_col().children(options).into_any_element());
            }
        } else {
            body.push(div().text_color(theme.bad).child(tr("Вопрос не удалось разобрать.")).into_any_element());
        }
        if let Some(answer) = &card.answer {
            // Answered: show the verdict. Probe gives no feedback; exams reveal only at
            // the final report; practice hints come from the model without spoiling options.
            let probe = purpose == Some(crate::agent::tools::Purpose::Probe);
            let practice = purpose == Some(crate::agent::tools::Purpose::Practice);
            let exam_in_progress = purpose == Some(crate::agent::tools::Purpose::Exam) && !self.engine.state.exam.finished();
            let show_feedback = !probe && !exam_in_progress;
            let show_verdict = show_feedback || answer.skipped;
            let reveal_answer = show_feedback && !practice;
            let verdict = if answer.skipped {
                (tr("Отложено"), theme.ink_dim)
            } else {
                match (answer.dont_know, answer.correct) {
                    (true, _) => (tr("Не знаю"), theme.ink_dim),
                    (_, Some(true)) => (tr("Верно"), theme.ok),
                    (_, Some(false)) => (tr("Неверно"), theme.bad),
                    _ => (tr("Ответ отправлен"), theme.ink_dim),
                }
            };
            let explain_wrong = !answer.skipped && answer.correct != Some(true);
            // For choice questions the picked options themselves stay highlighted; only a
            // purely written answer (no picked options) is echoed as an answer line.
            let picked_options = is_choice
                && args.as_ref().is_some_and(|a| !self.selected_for(card, a.options.len()).is_empty());
            let merged = !is_choice && !answer.answer.is_empty() && answer.answer == answer.reasoning;
            body.push(
                div()
                    .mt_3()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(show_verdict || (answer.confidence.is_some() && show_feedback), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(show_verdict, |d| {
                                    d.child(div().px_2().py(spx(3.)).rounded_full().bg(verdict.1.opacity(0.12)).text_size(tpx(12.)).font_weight(gpui::FontWeight::MEDIUM).text_color(verdict.1).child(verdict.0.to_string()))
                                })
                                .when(answer.confidence.is_some() && show_feedback, |d| d.child(div().text_size(tpx(12.)).text_color(theme.ink_faint).child(trf("Уверенность: {}%", &[&answer.confidence.unwrap_or(0)])))),
                        )
                    })
                    .when(!picked_options && !answer.answer.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_baseline()
                                .text_size(tpx(14.))
                                .text_color(theme.ink)
                                .child(div().child(if merged { tr("Ответ и решение: ") } else { tr("Ответ: ") }))
                                .children(render_text(&answer.answer, 14., &theme, &self.math, cx)),
                        )
                    })
                    .when(!answer.reasoning.is_empty() && !merged, |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(spx(1.))
                                .text_size(tpx(13.))
                                .line_height(tpx(18.))
                                .text_color(theme.ink_dim)
                                .child(div().font_weight(gpui::FontWeight::MEDIUM).child(tr("Рассуждения:")))
                                .child(div().flex().flex_col().children(render_text(&answer.reasoning, 13., &theme, &self.math, cx))),
                        )
                    })
                    .when(!answer.attachments.is_empty(), |d| {
                        d.child(
                            div().flex().flex_wrap().gap_1().children(answer.attachments.iter().enumerate().map(|(ai, name)| {
                                div()
                                    .id(gpui::ElementId::Name(format!("ans-att-{index}-{ai}").into()))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py(spx(2.))
                                    .rounded(Theme::radius_sm())
                                    .border_1()
                                    .border_color(theme.line2)
                                    .bg(theme.code_bg)
                                    .text_size(tpx(12.))
                                    .text_color(theme.ink_dim)
                                    .child(icon(icon_paperclip(), theme.ink_dim, spx(12.)))
                                    .child(name.clone())
                                    .into_any_element()
                            })),
                        )
                    })
                    .into_any_element(),
            );
            if reveal_answer && explain_wrong && !answer.skipped {
                let correct_text = args.as_ref().map(|a| match &a.correct {
                    CorrectAnswer::Choice(indices) => {
                        let mut indices = indices.clone();
                        indices.sort_unstable();
                        indices
                            .iter()
                            .filter_map(|i| a.options.get(*i).map(|option| format!("{}. {}", letter(*i), option)))
                            .collect::<Vec<_>>()
                            .join("; ")
                    }
                    CorrectAnswer::Model(model) => model.clone(),
                    CorrectAnswer::None => String::new(),
                }).unwrap_or_default();
                if !correct_text.is_empty() {
                    body.push(
                        div()
                            .mt_2()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .text_size(tpx(13.5))
                            .text_color(theme.ok)
                            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Правильный ответ: ")))
                            .children(if is_choice {
                                inline_words(&correct_text, 13.5, &theme, &self.math, cx)
                            } else {
                                render_text(&correct_text, 13.5, &theme, &self.math, cx)
                            })
                            .into_any_element(),
                    );
                }
                if let Some(explanation) = args.as_ref().map(|a| a.explanation.clone()).filter(|e| !e.is_empty()) {
                    let collapsed = self.collapsed_explanations.contains(&card.call.id);
                    let call_id = card.call.id.clone();
                    body.push(
                        div()
                            .mt_2()
                            .w_full()
                            .rounded(Theme::radius_sm())
                            .bg(theme.code_bg)
                            .border_l_2()
                            .border_color(theme.line2)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id(gpui::ElementId::Name(format!("expl-{index}").into()))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|st| st.bg(theme.paper2))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.collapsed_explanations.contains(&call_id) {
                                            this.collapsed_explanations.remove(&call_id);
                                        } else {
                                            this.collapsed_explanations.insert(call_id.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon(if collapsed { icon_expand() } else { icon_chevron_down() }, theme.ink_dim, spx(14.)))
                                    .child(div().text_size(tpx(12.)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.ink_dim).child(tr("Объяснение")))
                                    .into_any_element(),
                            )
                            .when(!collapsed, |d| d.child(div().px_3().pb_3().flex().flex_col().children(render(&explanation, &theme, &self.math, cx))))
                            .into_any_element(),
                    );
                }
            }
        } else if is_pending {
            let a = args.as_ref().map(|a| (a.kind, a.ask_confidence));
            let free_text = matches!(a, Some((QuestionKind::FreeText, _)));
            // Free-text tasks have one combined field for the answer and solution; choice
            // tasks keep the options and a separate reasoning field.
            let field = if free_text { self.answer.clone() } else { self.reasoning.clone() };
            let (mic_id, mic_target) = if free_text { ("mic-answer", DictTarget::Answer) } else { ("mic-reasoning", DictTarget::Reasoning) };
            let label = if free_text { tr("Ответ и решение") } else { tr("Рассуждения / решение") };
            body.push(div().mt_3().w_full().pt_2().border_t_1().border_color(theme.line).text_size(tpx(12.)).text_color(theme.ink_faint).child(label).into_any_element());
            body.push(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(spx(120.)).child(field))
                    .child(
                        div()
                            .id("attach-answer")
                            .size(spx(32.))
                            .flex_shrink_0()
                            .rounded(Theme::radius_sm())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme.ink_dim)
                            .hover(|st| st.bg(theme.paper2))
                            .tooltip(tooltip(tr("Прикрепить фото или файл к решению")))
                            .on_click(cx.listener(|this, _, _, cx| this.attach_answer_files(cx)))
                            .child(icon(icon_paperclip(), theme.ink_dim, spx(15.))),
                    )
                    .child(mic_button(mic_id, &theme, self.dictating && self.dictation_target == mic_target, spx(32.), cx.listener(move |this, _, window, cx| {
                        this.dictation_target = mic_target;
                        this.start_or_toggle_dictation(window, cx);
                    }), cx.listener(|this, _, _, cx| {
                        this.stop_hold_dictation(cx);
                    })))
                    .into_any_element(),
            );
            if !self.answer_files.is_empty() {
                body.push(
                    div()
                        .mt_2()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(self.answer_files.iter().enumerate().map(|(fi, path)| {
                            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                            div()
                                .id(gpui::ElementId::Name(format!("answer-file-{fi}").into()))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py(spx(3.))
                                .rounded(Theme::radius_sm())
                                .border_1()
                                .border_color(theme.line2)
                                .bg(theme.code_bg)
                                .text_size(tpx(12.))
                                .text_color(theme.ink_dim)
                                .child(icon(icon_paperclip(), theme.ink_dim, spx(12.)))
                                .child(name)
                                .child(
                                    div()
                                        .id(gpui::ElementId::Name(format!("answer-file-remove-{fi}").into()))
                                        .cursor(CursorStyle::PointingHand)
                                        .text_color(theme.ink_faint)
                                        .hover(|st| st.text_color(theme.ink))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if fi < this.answer_files.len() {
                                                this.answer_files.remove(fi);
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon(icon_x(), theme.ink_faint, spx(11.))),
                                )
                                .into_any_element()
                        }))
                        .into_any_element(),
                );
            }
            // Live partial of the dictated text, next to the field it belongs to.
            if self.dictating && self.dictation_target != DictTarget::Composer && !self.partial.is_empty() {
                body.push(div().text_size(tpx(12.)).italic().text_color(theme.ink_faint).child(format!(" {}…", self.partial)).into_any_element());
            }
            if let Some((_, true)) = a {
                body.push(div().mt_2().w_full().text_size(tpx(12.)).text_color(theme.ink_faint).child(tr("Насколько вы уверены?")).into_any_element());
                body.push(div().w_full().child(self.slider.clone()).into_any_element());
            }
            body.push(
                div().mt_4().w_full().flex().flex_wrap().items_center().gap_2().child(
                    button("answer-submit", &theme, ButtonKind::Primary)
                        .on_click(cx.listener(|this, _, window, cx| this.submit_answer(false, window, cx)))
                        .child(tr("Ответить")),
                )
                .child(button("answer-dont-know", &theme, ButtonKind::Ghost).on_click(cx.listener(|this, _, window, cx| this.submit_answer(true, window, cx))).child(tr("Не знаю")))
                .when(purpose == Some(crate::agent::tools::Purpose::Exam), |d| {
                    d.child(
                        button("answer-skip", &theme, ButtonKind::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.skip_question(cx)))
                            .child(tr("Вернуться позже")),
                    )
                })
                .into_any_element(),
            );
        }
        // Part of the assistant's turn: full width, no card (the learner's own messages
        // are the only bubbles in the transcript). min_w_0 lets long option and
        // reasoning text wrap instead of stretching the row.
        div()
            .id(gpui::ElementId::Name(format!("question-{index}").into()))
            .flex_1()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .children(body)
            .into_any_element()
    }

    fn render_item(&self, item: &Item, index: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme(cx);
        match item {
            Item::UserText(text) => div()
                .flex()
                .justify_end()
                .my(spx(6.))
                .child(
                    div()
                        .max_w(relative(0.78))
                        .px_4()
                        .py_2()
                        .rounded(Theme::radius())
                        .bg(theme.accent)
                        .text_color(theme.accent_ink)
                        .text_size(tpx(14.5))
                        .line_height(tpx(21.))
                        .child(text.clone()),
                )
                .into_any_element(),
            Item::AssistantText(text) => div().my(spx(8.)).flex().flex_col().children(render(text, &theme, &self.math, cx)).into_any_element(),
            Item::Question(card) => div().my(spx(10.)).flex().w_full().child(self.render_question(card, index, cx)).into_any_element(),
            Item::Phase(phase) => {
                let label = match phase {
                    Phase::Explore => tr("Выбор направления"),
                    Phase::Probe => tr("Проверка текущих знаний"),
                    Phase::Plan => tr("Составление плана"),
                    Phase::Teach => tr("Обучение"),
                    Phase::Practice => tr("Практика"),
                    Phase::Exam => tr("Экзамен"),
                    Phase::Done => tr("Материал пройден"),
                };
                div().flex().justify_center().my(spx(10.)).child(
                    div().px_3().py(spx(4.)).rounded_full().border_1().border_color(theme.line2).text_size(tpx(11.)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.ink_dim).child(label.to_string()),
                )
                .into_any_element()
            }
            Item::ExamReport(report) => {
                let passed = report.per_question.iter().filter(|v| v.passed).count();
                let color = if report.score >= 0.8 { theme.ok } else if report.score >= 0.5 { theme.warn } else { theme.bad };
                div().my(spx(12.)).p_4().rounded(Theme::radius()).bg(theme.card).border_1().border_color(theme.line).flex().flex_col().gap_2()
                    .child(div().text_size(tpx(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink_faint).child(tr("РЕЗУЛЬТАТ ЭКЗАМЕНА")))
                    .child(div().flex().flex_wrap().items_end().gap_2()
                        .child(div().text_size(tpx(32.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(color).child(format!("{:.0}%", report.score * 100.)))
                        .child(div().pb(spx(6.)).text_size(tpx(13.)).text_color(theme.ink_dim).child(trf("{} из {} верно", &[&passed, &report.per_question.len()])))
                        .when(report.duration_secs > 0, |d| d.child(div().pb(spx(6.)).flex().items_center().gap_1().text_size(tpx(12.)).text_color(theme.ink_faint).child(icon(icon_clock(), theme.ink_faint, spx(13.))).child(trf("Время: {}", &[&fmt_duration(report.duration_secs)])))))
                    .when(!report.summary.is_empty(), |d| d.child(div().flex().flex_col().children(render(&report.summary, &theme, &self.math, cx))))
                    .children((0..report.per_question.len()).map(|i| {
                        let verdict = &report.per_question[i];
                        let (mark, color) = if verdict.passed { ("✓", theme.ok) } else { ("✗", theme.bad) };
                        let question = report.question_texts.get(i).cloned().unwrap_or_default();
                        let duration = report.question_durations.get(i).copied().unwrap_or(0);
                        div()
                            .mt_1()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme.line)
                            .flex()
                            .items_start()
                            .gap_2()
                            .text_size(tpx(13.))
                            .child(div().flex_shrink_0().w(spx(28.)).text_color(color).child(format!("{}. {mark}", i + 1)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(spx(2.))
                                    .child(div().text_color(theme.ink).flex().flex_wrap().items_center().children(inline_words(&question, 13., &theme, &self.math, cx)))
                                    .when(duration > 0, |d| d.child(div().flex().items_center().gap_1().text_size(tpx(11.5)).text_color(theme.ink_faint).child(icon(icon_clock(), theme.ink_faint, spx(11.))).child(fmt_duration(duration))))
                                    .when(!verdict.comment.is_empty(), |d| d.child(div().text_size(tpx(12.5)).text_color(theme.ink_dim).child(verdict.comment.clone()))),
                            )
                            .into_any_element()
                    }))
                    .into_any_element()
            }
            Item::Notice(_) => div().into_any_element(),
            Item::Source { name, chars } => div()
                .my(spx(8.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(gpui::ElementId::Name(format!("source-{name}").into()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py(spx(5.))
                        .rounded(Theme::radius_sm())
                        .border_1()
                        .border_color(theme.line2)
                        .bg(theme.code_bg)
                        .text_size(tpx(12.5))
                        .text_color(theme.ink_dim)
                        .child(icon(icon_paperclip(), theme.ink_dim, spx(14.)))
                        .child(if *chars > 0 { format!("{name} · {chars}") } else { name.clone() }),
                )
                .into_any_element(),
        }
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme(cx);
        // While a question is pending the answer form is inside the question card;
        // the composer would only distract, so it is hidden completely.
        if self.engine.state.pending.is_some() {
            return div().into_any_element();
        }
        let exam_over = self.engine.state.phase == Phase::Exam && self.engine.state.exam.finished();
        let dict_mode_toggle = self.cfg.dictation.mode == crate::config::DictationMode::Toggle;
        let mic_active = self.dictating;
        div()
            .border_t_1()
            .border_color(theme.line)
            .px_6()
            .py_4()
            .flex()
            .flex_col()
            .gap_2()
            .when(!self.pending_files.is_empty(), |d| {
                let chips: Vec<gpui::AnyElement> = self
                    .pending_files
                    .iter()
                    .enumerate()
                    .map(|(i, path)| {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                        div()
                            .id(gpui::ElementId::Name(format!("pending-{i}").into()))
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py(spx(3.))
                            .rounded(Theme::radius_sm())
                            .border_1()
                            .border_color(theme.line2)
                            .bg(theme.code_bg)
                            .text_size(tpx(12.))
                            .text_color(theme.ink_dim)
                            .child(icon(icon_paperclip(), theme.ink_dim, spx(12.)))
                            .child(name)
                            .child(
                                div()
                                    .id(gpui::ElementId::Name(format!("pending-remove-{i}").into()))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(theme.ink_faint)
                                    .hover(|st| st.text_color(theme.ink))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pending_files.remove(i);
                                        cx.notify();
                                    }))
                                    .child(icon(icon_x(), theme.ink_faint, spx(11.))),
                            )
                            .into_any_element()
                    })
                    .collect();
                d.child(div().flex().flex_wrap().gap_2().children(chips))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_2()
                    .pl_4()
                    .rounded(Theme::radius())
                    .border_1()
                    .border_color(theme.line2)
                    .bg(theme.card)
                    .child(div().id("composer-scroll").flex_1().min_w(spx(120.)).max_h(spx(160.)).overflow_y_scroll().flex().items_center().child(self.composer.clone()))
                    .child(
                        div()
                            .id("attach")
                            .size(spx(36.))
                            .rounded(Theme::radius_sm())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme.ink_dim)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(|this, _, _, cx| this.attach_files(cx)))
                            .child(icon(icon_paperclip(), theme.ink_dim, spx(16.))),
                    )
                    .child(mic_button("mic-composer", &theme, mic_active, spx(36.), cx.listener(move |this, _, window, cx| {
                        this.dictation_target = DictTarget::Composer;
                        this.start_or_toggle_dictation(window, cx);
                    }), cx.listener(move |this, _, _, cx| {
                        this.stop_hold_dictation(cx);
                    })))
                    .child(if self.busy {
                        button("stop", &theme, ButtonKind::Danger).on_click(cx.listener(|this, _, _, cx| this.cancel(cx))).child(icon(icon_x(), theme.bad, spx(14.))).child(tr("Стоп")).into_any_element()
                    } else {
                        button("send", &theme, ButtonKind::Primary).on_click(cx.listener(|this, _, _, cx| this.submit_composer(cx))).child(icon(icon_send(), theme.accent_ink, spx(15.))).into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_size(tpx(12.))
                    .text_color(theme.ink_faint)
                    .when(!self.partial.is_empty(), |d| d.child(div().italic().child(format!(" {}…", self.partial))))
                    .when(self.partial.is_empty(), |d| d.child(div().child(if dict_mode_toggle { tr("Enter — отправить · Shift+Enter — новая строка · микрофон — клик начать/остановить") } else { tr("Enter — отправить · Shift+Enter — новая строка · микрофон — удерживать") }))),
            )
            .when(exam_over, |d| d.child(div().text_size(tpx(12.)).text_color(theme.ink_faint).child(tr("Экзамен завершён. Отчёт сохранён в папке сессии."))))
            .into_any_element()
    }

    fn dictation_start(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let dictation = cx.global::<super::DictationGlobal>().0.clone();
        dictation.start()
    }

    /// A mic button was pressed: start recording, or flip it off in toggle mode.
    fn start_or_toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let toggle = self.cfg.dictation.mode == crate::config::DictationMode::Toggle;
        if toggle {
            let on = !self.dictating;
            self.set_dictating(on, cx);
            if on {
                let _ = self.dictation_start(window, cx);
            } else {
                self.dictation_stop(cx);
            }
        } else if !self.dictating {
            self.set_dictating(true, cx);
            let _ = self.dictation_start(window, cx);
        }
    }

    /// The mic button was released (hold-to-talk mode).
    fn stop_hold_dictation(&mut self, cx: &mut Context<Self>) {
        let toggle = self.cfg.dictation.mode == crate::config::DictationMode::Toggle;
        if !toggle && self.dictating {
            self.set_dictating(false, cx);
            self.dictation_stop(cx);
        }
    }

    fn dictation_stop(&mut self, cx: &mut Context<Self>) {
        let _ = cx.global::<super::DictationGlobal>().0.clone().stop();
    }
}

fn letter(index: usize) -> String {
    ((b'A' + index.min(25) as u8) as char).to_string()
}

fn fmt_duration(secs: u64) -> String {
    if secs < 60 {
        trf("{} с", &[&secs])
    } else if secs < 3600 {
        trf("{} мин {} с", &[&(secs / 60), &format!("{:02}", secs % 60)])
    } else {
        trf("{} ч {} мин", &[&(secs / 3600), &format!("{:02}", (secs % 3600) / 60)])
    }
}

fn research_error_label(tool: &str, error: &str) -> String {
    match tool {
        crate::agent::tools::TOOL_WEB_SEARCH => trf("Ошибка веб-поиска: {}", &[&error]),
        crate::agent::tools::TOOL_READ_PAGE => trf("Ошибка чтения страницы: {}", &[&error]),
        _ => trf("Ошибка исследования: {}", &[&error]),
    }
}

/// Inline markdown (with LaTeX) of a short label, laid out as wrapping atoms.
fn inline_words(text: &str, size: f32, theme: &Theme, math: &MathCache, cx: &mut App) -> Vec<gpui::AnyElement> {
    render_inline_text(text, size, theme, math, cx)
}

use super::scale::{spx, tpx};

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        self.math.set_figure_dir(self.engine.dir.join("figures"));
        self.narrow = window.viewport_size().width < Theme::compact_width();
        let narrow = self.narrow;
        let streaming = !self.streaming.is_empty();
        let items = self.engine.state.items.clone();
        if self.follow {
            // Consumed by the scroll container during layout, once the real height is known.
            self.scroll.scroll_to_bottom();
            self.follow = false;
        }
        // Without the plan panel the chat column would sit in a gray frame; using the
        // same paper colour everywhere makes the transition invisible.
        let plan_open = self.show_plan && !narrow;
        let text_menu = self.text_menu.as_ref().map(|m| (m.x, m.y, m.quote.clone()));
        let ask_modal = self.ask_modal.as_ref().map(|m| {
            (m.quote.clone(), m.question.clone(), m.answer.clone(), m.streaming.clone(), m.busy, m.error.clone())
        });
        let origin_cell = self.root_origin.clone();
        let origin_probe = gpui::canvas(
            move |bounds, _window, _cx| origin_cell.set(bounds.origin),
            |_bounds, _state, _window, _cx| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .id("session-view")
            .size_full()
            .relative()
            .bg(if plan_open { theme.paper2 } else { theme.paper })
            .text_color(theme.ink)
            .font_family(super::theme::FONT)
            .track_focus(&self.focus)
            .key_context("SessionView")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.handle_view_key(event, window, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, event: &MouseDownEvent, _, cx| this.open_text_menu(event.position, cx)))
            .child(origin_probe)
            .flex()
            .child(
                // The chat area is a column flex container; the chat column fills its
                // height (so the transcript can shrink and scroll) and is centered
                // horizontally by auto margins.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h(spx(0.))
                            .w_full()
                            .flex()
                            .flex_col()
                            .bg(theme.paper)
                            .when(plan_open, |d| d.border_l_1().border_r_1())
                            .border_color(theme.line)
                            .child(
                                div().w_full().flex().justify_center().child(
                                    div().w_full().max_w(spx(900.)).flex().flex_col().child(self.render_header(cx)),
                                ),
                            )
                            .child(
                                div()
                                    .id("transcript")
                                    .w_full()
                                    .flex_1()
                                    .min_h(spx(0.))
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&self.scroll)
                                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.follow = false))
                                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.math.selection.finish(cx)))
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(spx(900.))
                                            .mx_auto()
                                            .py_6()
                                            .px_6()
                                            .flex()
                                            .flex_col()
                                            .when(self.engine.state.phase == Phase::Explore, |d| {
                                                d.child(
                                                    div()
                                                        .mb_4()
                                                        .p_4()
                                                        .rounded(Theme::radius())
                                                        .border_1()
                                                        .border_color(theme.line2)
                                                        .bg(theme.code_bg)
                                                        .flex()
                                                        .items_center()
                                                        .gap_3()
                                                        .child(icon(icon_search_web(), theme.ink_dim, spx(18.)))
                                                        .child(div().flex_1().min_w_0().text_size(tpx(13.)).line_height(tpx(19.)).text_color(theme.ink_dim).child(tr("Исследовательский чат: обсудите с моделью, с чего начать. Направление выбрано — нажмите кнопку, чтобы перейти к обучению."))),
                                                )
                                            })
                                            .children(items.iter().enumerate().map(|(i, item)| self.render_item(item, i, cx)))
                                            .when(streaming, |d| {
                                                d.child(div().my(spx(8.)).flex().flex_col().children(render(&self.streaming.clone(), &theme, &self.math, cx)).child(div().text_color(theme.ink_faint).child("▌")))
                                            })
                                            .when(self.busy && !streaming, |d| {
                                                let label = if self.retry_attempt > 0 {
                                                    trf("Ошибка запроса. Повторная попытка {}/{}…", &[&self.retry_attempt, &MAX_AUTO_RETRIES])
                                                } else {
                                                    self.activity.label()
                                                };
                                                d.child(div().my(spx(8.)).child(activity_status(&label, &theme)))
                                            })
                                            .when(self.show_retry(), |d| {
                                                let error = self.retry_error.clone();
                                                d.child(
                                                    div()
                                                        .mt_4()
                                                        .flex()
                                                        .flex_col()
                                                        .items_center()
                                                        .gap_2()
                                                        .when(error.is_some(), |d| {
                                                            d.child(
                                                                div()
                                                                    .max_w(spx(560.))
                                                                    .text_center()
                                                                    .text_size(tpx(12.5))
                                                                    .text_color(theme.bad)
                                                                    .child(error.unwrap_or_default()),
                                                            )
                                                        })
                                                        .child(
                                                            button("retry-request", &theme, ButtonKind::Primary)
                                                                .on_click(cx.listener(|this, _, _, cx| this.retry_request(cx)))
                                                                .child(tr("Попробовать снова")),
                                                        ),
                                                )
                                            })
                                            .when(
                                                self.engine.state.phase == Phase::Practice && self.engine.state.pending.is_none() && !self.busy,
                                                |d| {
                                                    d.child(
                                                        div().mt_4().flex().justify_center().child(
                                                            button("practice-continue", &theme, ButtonKind::Outline)
                                                                .on_click(cx.listener(|this, _, _, cx| this.start_practice(cx)))
                                                                .child(icon(icon_practice(), theme.ink, spx(15.)))
                                                                .child(tr("Продолжить практику")),
                                                        ),
                                                    )
                                                },
                                            ),
                                    ),
                            )
                            .child(
                                div().w_full().flex().justify_center().child(
                                    div().w_full().max_w(spx(900.)).flex().flex_col().child(self.render_composer(cx)),
                                ),
                            ),
                    ),
            )
            .when(self.show_plan && !narrow, |d| d.child(self.render_plan_panel(cx)))
            .children(text_menu.as_ref().map(|_| {
                div()
                    .id("text-menu-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.text_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                        this.text_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
            }))
            .children(text_menu.map(|(x, y, quote)| {
                let copy_quote = quote.clone();
                div()
                    .id("text-menu")
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(spx(200.))
                    .p_1()
                    .rounded(Theme::radius_sm())
                    .bg(theme.card)
                    .border_1()
                    .border_color(theme.line2)
                    .shadow_md()
                    .flex()
                    .flex_col()
                    .gap(spx(1.))
                    .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .child(
                        div()
                            .id("text-copy")
                            .px_3()
                            .py_2()
                            .rounded(spx(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(13.))
                            .text_color(theme.ink)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_quote.clone()));
                                this.text_menu = None;
                                cx.notify();
                            }))
                            .child(tr("Скопировать")),
                    )
                    .child(
                        div()
                            .id("text-ask")
                            .px_3()
                            .py_2()
                            .rounded(spx(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(13.))
                            .text_color(theme.ink)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(|this, _, window, cx| this.open_ask_modal(window, cx)))
                            .child(tr("Задать вопрос")),
                    )
            }))
            .children(ask_modal.map(|(quote, question, answer, streaming, busy, error)| {
                let answer_elements = render(&answer, &theme, &self.math, cx);
                let streaming_elements = render(&streaming, &theme, &self.math, cx);
                div()
                    .id("ask-overlay")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .bg(theme.ink.opacity(0.32))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_ask_modal(cx)))
                    .child(
                        div()
                            .id("ask-card")
                            .w_full()
                            .max_w(spx(720.))
                            .max_h(spx(760.))
                            .p_5()
                            .rounded(Theme::radius())
                            .bg(theme.paper)
                            .border_1()
                            .border_color(theme.line2)
                            .shadow_xl()
                            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).child(tr("Вопрос по фрагменту")))
                                    .child(
                                        div()
                                            .id("ask-close")
                                            .size(spx(28.))
                                            .rounded(Theme::radius_sm())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor(CursorStyle::PointingHand)
                                            .text_color(theme.ink_dim)
                                            .hover(|st| st.bg(theme.paper2))
                                            .on_click(cx.listener(|this, _, _, cx| this.close_ask_modal(cx)))
                                            .child(icon(icon_x(), theme.ink_dim, spx(15.))),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ask-quote-scroll")
                                    .w_full()
                                    .max_h(spx(140.))
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .p_3()
                                    .rounded(Theme::radius_sm())
                                    .bg(theme.code_bg)
                                    .border_l_2()
                                    .border_color(theme.line2)
                                    .text_size(tpx(13.))
                                    .line_height(tpx(19.))
                                    .text_color(theme.ink_dim)
                                    .child(quote),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().min_w(spx(120.)).child(question))
                                    .when(!busy, |d| {
                                        d.child(
                                            button("ask-send", &theme, ButtonKind::Primary)
                                                .flex_shrink_0()
                                                .on_click(cx.listener(|this, _, _, cx| this.submit_ask(None, cx)))
                                                .child(tr("Спросить")),
                                        )
                                    })
                                    .when(busy, |d| {
                                        d.child(div().flex_shrink_0().text_size(tpx(12.5)).text_color(theme.ink_faint).child(tr("Думаю…")))
                                    }),
                            )
                            .when(error.is_some() || !answer.is_empty() || !streaming.is_empty() || busy, |d| {
                                d.child(
                                    div()
                                        .id("ask-answer-scroll")
                                        .w_full()
                                        .max_h(spx(340.))
                                        .overflow_y_scroll()
                                        .restrict_scroll_to_axis()
                                        .p_4()
                                        .rounded(Theme::radius_sm())
                                        .border_1()
                                        .border_color(theme.line)
                                        .bg(theme.card)
                                        .flex()
                                        .flex_col()
                                        .when(error.is_some(), |d| {
                                            d.child(div().text_size(tpx(13.)).text_color(theme.bad).child(error.clone().unwrap_or_default()))
                                        })
                                        .when(!answer.is_empty(), |d| d.children(answer_elements))
                                        .when(!streaming.is_empty(), |d| {
                                            d.children(streaming_elements).when(busy, |d| d.child(div().text_color(theme.ink_faint).child("▌")))
                                        })
                                        .when(busy && answer.is_empty() && streaming.is_empty(), |d| {
                                            d.child(activity_status(&tr("Думаю…"), &theme))
                                        }),
                                )
                            }),
                    )
            }))
    }
}
