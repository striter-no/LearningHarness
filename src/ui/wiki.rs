//! Wiki mode screen: article view with outline / clarification chat side panel.

use crate::config::Config;
use crate::lang::{tr, trf};
use crate::wiki::{self, WikiChatMessage};
use futures::StreamExt;
use gpui::{
    div, App, AppContext, Context, CursorStyle, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled, Task,
    Window, prelude::FluentBuilder, relative,
};
use std::sync::Arc;

use super::markdown_view::{render, MathCache};
use super::session::activity_status;
use super::theme::Theme;
use super::widgets::{button, icon, icon_back, icon_book, icon_chat, icon_download, icon_paperclip, icon_send, icon_x, mic_button, tooltip, ButtonKind, TextField};

pub enum WikiEvent {
    Left,
    Toast(String),
    Info(String),
    Saved(String),
}

struct AbortOnDrop(Option<tokio::task::AbortHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Content,
    Explain,
}

pub struct WikiView {
    cfg: Config,
    math: Arc<MathCache>,
    slug: String,
    title: String,
    content: String,
    chat: Vec<WikiChatMessage>,
    chat_input: Entity<TextField>,
    chat_files: Vec<std::path::PathBuf>,
    dictating: bool,
    partial: String,
    busy: bool,
    activity: String,
    /// Right side panel (explanation chat / contents) is closed by default.
    show_panel: bool,
    panel: Panel,
    scroll: ScrollHandle,
    chat_scroll: ScrollHandle,
    chat_follow: bool,
    narrow: bool,
    task: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventEmitter<WikiEvent> for WikiView {}

impl WikiView {
    pub fn new_generate(cfg: Config, query: String, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) -> Self {
        let title = {
            let line = query
                .lines()
                .map(|line| line.trim().trim_start_matches('#').trim())
                .find(|line| !line.is_empty())
                .map(|line| line.chars().take(80).collect::<String>());
            match line {
                Some(line) => line,
                None => files
                    .first()
                    .and_then(|p| p.file_stem().and_then(|s| s.to_str()))
                    .map(|s| s.chars().take(80).collect::<String>())
                    .unwrap_or_else(|| tr("Статья")),
            }
        };
        let slug = wiki::unique_slug(&title);
        let placeholder = format!("# {title}\n\n_{}_\n", tr("Статья готовится…"));
        let _ = wiki::save_article(&slug, &placeholder);
        let _ = wiki::save_chat(&slug, &[]);
        let mut view = Self::base(cfg.clone(), slug.clone(), title.clone(), placeholder, Vec::new(), cx);
        view.busy = true;
        view.activity = tr("Составляю план исследования…");
        let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded::<String>();
        let progress: wiki::WikiProgress = std::sync::Arc::new(move |message| {
            let _ = progress_tx.unbounded_send(message);
        });
        cx.spawn(async move |this, cx| {
            while let Some(message) = progress_rx.next().await {
                let _ = this.update(cx, |v, cx| {
                    v.activity = message;
                    cx.notify();
                });
            }
        })
        .detach();
        let task = cx.spawn(async move |this, cx| {
            let cfg = cfg.clone();
            let query = query.clone();
            let files = files.clone();
            let slug = slug.clone();
            let fallback_title = title.clone();
            let progress = progress.clone();
            let handle = super::tokio_runtime().spawn(async move {
                wiki::generate_article(&cfg, &query, &files, Some(progress)).await
            });
            let _guard = AbortOnDrop(Some(handle.abort_handle()));
            let result = handle.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match result {
                    Ok(Ok(run)) => {
                        let fallback = fallback_title.clone();
                        match wiki::save_article(&slug, &run.content) {
                            Ok(article) => {
                                v.title = article.title;
                                v.content = article.content;
                                let _ = wiki::save_chat(&slug, &v.chat);
                                cx.emit(WikiEvent::Saved(slug.clone()));
                            }
                            Err(e) => {
                                v.title = wiki::title_from_markdown(&run.content, &fallback);
                                v.content = run.content;
                                cx.emit(WikiEvent::Toast(trf("Не удалось сохранить статью: {}", &[&e])));
                                cx.emit(WikiEvent::Saved(slug.clone()));
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        let content = format!("# {fallback_title}\n\n_{}_\n", trf("Не удалось подготовить статью: {}", &[&e]));
                        let _ = wiki::save_article(&slug, &content);
                        v.title = fallback_title.clone();
                        v.content = content;
                        cx.emit(WikiEvent::Toast(trf("Ошибка генерации статьи: {}", &[&e])));
                        cx.emit(WikiEvent::Saved(slug.clone()));
                    }
                    Err(e) => {
                        cx.emit(WikiEvent::Toast(trf("Задача отменена: {}", &[&e])));
                    }
                }
                cx.notify();
            });
        });
        view.task = Some(task);
        view
    }

    /// Refresh this view from disk (e.g. when the same article finished generating
    /// in a background view).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(article) = wiki::load_article(&self.slug) {
            self.title = article.title;
            self.content = article.content;
        }
        self.chat = wiki::load_chat(&self.slug);
        cx.notify();
    }

    pub fn new_open(cfg: Config, slug: &str, cx: &mut Context<Self>) -> Self {
        let article = wiki::load_article(slug);
        let chat = wiki::load_chat(slug);
        match article {
            Some(a) => Self::base(cfg, a.slug, a.title, a.content, chat, cx),
            None => Self::base(cfg, slug.to_string(), slug.replace('_', " "), String::new(), chat, cx),
        }
    }

    fn base(
        cfg: Config,
        slug: String,
        title: String,
        content: String,
        chat: Vec<WikiChatMessage>,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.weak_entity();
        let chat_input = cx.new(|cx| {
            let mut f = TextField::new(cx, "Спросите о непонятном месте — пояснение добавится в статью…").multi_line();
            f.on_submit = Some(Box::new(move |text, _window, cx| {
                let text = text.to_string();
                let _ = view.update(cx, |v, cx| v.submit_clarification(text, cx));
            }));
            f
        });
        cx.observe(&chat_input, |_, _, cx| cx.notify()).detach();
        let math = cx.global::<super::MathGlobal>().0.clone();
        let focus = cx.focus_handle();
        math.selection.set_focus(focus.clone());
        Self {
            cfg,
            math,
            slug,
            title,
            content,
            chat,
            chat_input,
            chat_files: Vec::new(),
            dictating: false,
            partial: String::new(),
            busy: false,
            activity: String::new(),
            show_panel: false,
            panel: Panel::Explain,
            scroll: ScrollHandle::new(),
            chat_scroll: ScrollHandle::new(),
            chat_follow: false,
            narrow: false,
            task: None,
            focus,
        }
    }

    fn theme(&self, cx: &App) -> Theme {
        cx.global::<super::ThemeGlobal>().0.clone()
    }

    pub fn slug(&self) -> Option<&str> {
        (!self.slug.is_empty()).then_some(self.slug.as_str())
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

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

    pub fn dictation_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.chat_input.update(cx, |f, cx| {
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

    fn attach_chat_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(list))) = paths.await else { return };
            let _ = this.update(cx, |v, cx| {
                v.chat_files.extend(list);
                cx.notify();
            });
        })
        .detach();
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
                self.math.selection.clear(cx);
                cx.notify();
            }
            _ => {}
        }
    }

    fn submit_clarification(&mut self, text: String, cx: &mut Context<Self>) {
        if self.busy || self.slug.is_empty() {
            return;
        }
        let question = text.trim().to_string();
        let files = std::mem::take(&mut self.chat_files);
        if question.is_empty() && files.is_empty() {
            return;
        }
        let shown = if question.is_empty() {
            let names: Vec<String> = files.iter().filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string)).collect();
            format!("📎 {}", names.join(", "))
        } else {
            question.clone()
        };
        let history = self.chat.clone();
        self.chat.push(WikiChatMessage { role: "user".into(), text: shown });
        self.chat_follow = true;
        let input = self.chat_input.clone();
        cx.spawn(async move |_, cx| {
            input.update(cx, |f, cx| f.clear(cx));
        })
        .detach();
        self.busy = true;
        self.activity = tr("Обдумываю уточнение…");
        let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded::<String>();
        let progress: wiki::WikiProgress = std::sync::Arc::new(move |message| {
            let _ = progress_tx.unbounded_send(message);
        });
        cx.spawn(async move |this, cx| {
            while let Some(message) = progress_rx.next().await {
                let _ = this.update(cx, |v, cx| {
                    v.activity = message;
                    cx.notify();
                });
            }
        })
        .detach();
        let cfg = self.cfg.clone();
        let content = self.content.clone();
        let slug = self.slug.clone();
        let fallback_title = self.title.clone();
        let task = cx.spawn(async move |this, cx| {
            let cfg2 = cfg.clone();
            let content2 = content.clone();
            let question2 = question.clone();
            let files2 = files.clone();
            let progress2 = progress.clone();
            let handle = super::tokio_runtime().spawn(async move {
                wiki::clarify_article(&cfg2, &content2, &history, &question2, &files2, Some(progress2)).await
            });
            let _guard = AbortOnDrop(Some(handle.abort_handle()));
            let result = handle.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match result {
                    Ok(Ok(run)) => {
                        let title = wiki::title_from_markdown(&run.content, &fallback_title);
                        match wiki::save_article(&slug, &run.content) {
                            Ok(article) => {
                                v.content = article.content;
                                v.title = article.title;
                            }
                            Err(e) => {
                                v.content = run.content;
                                v.title = title;
                                cx.emit(WikiEvent::Toast(trf("Не удалось сохранить статью: {}", &[&e])));
                            }
                        }
                        let reply = if run.reply.trim().is_empty() {
                            tr("Пояснение добавлено в статью.")
                        } else {
                            run.reply.trim().to_string()
                        };
                        v.chat.push(WikiChatMessage { role: "assistant".into(), text: reply });
                        let _ = wiki::save_chat(&slug, &v.chat);
                        v.chat_follow = true;
                        cx.emit(WikiEvent::Saved(slug.clone()));
                    }
                    Ok(Err(e)) => {
                        cx.emit(WikiEvent::Toast(trf("Ошибка уточнения: {}", &[&e])));
                    }
                    Err(e) => {
                        cx.emit(WikiEvent::Toast(trf("Задача отменена: {}", &[&e])));
                    }
                }
                cx.notify();
            });
        });
        self.task = Some(task);
        cx.notify();
    }

    fn submit_chat_input(&mut self, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).text.clone();
        self.submit_clarification(text, cx);
    }

    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        if self.slug.is_empty() {
            cx.emit(WikiEvent::Toast(tr("Статья ещё не сохранена.")));
            return;
        }
        match wiki::export_article_pdf(&self.slug) {
            Ok(path) => cx.emit(WikiEvent::Info(trf("PDF сохранён: {}", &[&path.display()]))),
            Err(e) => cx.emit(WikiEvent::Toast(trf("Не удалось экспортировать PDF: {}", &[&e]))),
        }
    }

    fn headings(&self) -> Vec<(u8, String)> {
        let mut out = Vec::new();
        for block in crate::markdown::parse(&self.content) {
            if let crate::markdown::Block::Heading(level, inlines) = block {
                let text: String = inlines.iter().map(|i| i.text.as_str()).collect::<String>();
                let text = text.trim().to_string();
                if !text.is_empty() {
                    out.push((level, text));
                }
            }
        }
        out
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        div()
            .w_full()
            .border_b_1()
            .border_color(theme.line)
            .px_6()
            .py_3()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("wiki-back")
                    .px_2()
                    .py_1()
                    .rounded(Theme::radius_sm())
                    .cursor(CursorStyle::PointingHand)
                    .text_color(theme.ink_dim)
                    .hover(|st| st.bg(theme.paper2))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(WikiEvent::Left)))
                    .child(icon(icon_back(), theme.ink_dim, spx(18.))),
            )
            .child(div().flex_1().min_w_0().text_size(tpx(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).text_ellipsis().child(self.title.clone()))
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
                    .child(tr("Вики")),
            )
            .child(
                button("wiki-export", &theme, ButtonKind::Outline)
                    .flex_shrink_0()
                    .tooltip(tooltip(tr("Экспортировать статью в PDF")))
                    .on_click(cx.listener(|this, _, _, cx| this.export_pdf(cx)))
                    .child(icon(icon_download(), theme.ink, spx(14.)))
                    .child(tr("PDF")),
            )
            .when(!self.narrow, |d| {
                d.child(
                    div()
                        .id("wiki-panel-toggle")
                        .size(spx(34.))
                        .flex_shrink_0()
                        .rounded(Theme::radius_sm())
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::PointingHand)
                        .when(self.show_panel, |d| d.bg(theme.paper2).text_color(theme.ink))
                        .when(!self.show_panel, |d| d.text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)))
                        .tooltip(tooltip(tr("Объяснение и содержание статьи")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_panel = !this.show_panel;
                            cx.notify();
                        }))
                        .child(icon(icon_chat(), if self.show_panel { theme.ink } else { theme.ink_dim }, spx(17.))),
                )
            })
    }

    fn render_chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        let mut messages: Vec<gpui::AnyElement> = Vec::new();
        if self.chat.is_empty() && !self.busy {
            messages.push(
                div()
                    .p_3()
                    .rounded(Theme::radius_sm())
                    .bg(theme.code_bg)
                    .text_size(tpx(13.))
                    .line_height(tpx(19.))
                    .text_color(theme.ink_dim)
                    .child(tr("Задайте вопрос по статье или укажите, что осталось непонятным. Модель объяснит и добавит пояснение в статью."))
                    .into_any_element(),
            );
        }
        for message in &self.chat {
            let is_user = message.role == "user";
            messages.push(
                div()
                    .flex()
                    .when(is_user, |d| d.justify_end())
                    .when(!is_user, |d| d.justify_start())
                    .child(
                        div()
                            .max_w(relative(0.9))
                            .px_3()
                            .py_2()
                            .rounded(Theme::radius_sm())
                            .when(is_user, |d| d.bg(theme.accent).text_color(theme.accent_ink))
                            .when(!is_user, |d| d.bg(theme.card).border_1().border_color(theme.line).text_color(theme.ink))
                            .text_size(tpx(13.))
                            .line_height(tpx(19.))
                            .child(message.text.clone()),
                    )
                    .into_any_element(),
            );
        }
        if self.busy {
            messages.push(div().child(activity_status(&self.activity, &theme)).into_any_element());
        }
        div()
            .flex_1()
            .min_h(gpui::px(0.))
            .w_full()
            .border_t_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .child(
                div()
                    .id("wiki-chat-scroll")
                    .flex_1()
                    .min_h(gpui::px(0.))
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.chat_scroll)
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(messages),
            )
            .when(!self.chat_files.is_empty(), |d| {
                d.child(
                    div()
                        .border_t_1()
                        .border_color(theme.line)
                        .px_3()
                        .pt_2()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(self.chat_files.iter().enumerate().map(|(fi, path)| {
                            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                            div()
                                .id(gpui::ElementId::Name(format!("wiki-chat-file-{fi}").into()))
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
                                        .id(gpui::ElementId::Name(format!("wiki-chat-file-remove-{fi}").into()))
                                        .cursor(CursorStyle::PointingHand)
                                        .text_color(theme.ink_faint)
                                        .hover(|st| st.text_color(theme.ink))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if fi < this.chat_files.len() {
                                                this.chat_files.remove(fi);
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon(icon_x(), theme.ink_faint, spx(11.))),
                                )
                                .into_any_element()
                        })),
                )
            })
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.line)
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(spx(80.)).child(self.chat_input.clone()))
                    .child(
                        div()
                            .id("wiki-chat-attach")
                            .size(spx(32.))
                            .flex_shrink_0()
                            .rounded(Theme::radius_sm())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme.ink_dim)
                            .hover(|st| st.bg(theme.paper2))
                            .tooltip(tooltip(tr("Прикрепить фото или файл")))
                            .on_click(cx.listener(|this, _, _, cx| this.attach_chat_files(cx)))
                            .child(icon(icon_paperclip(), theme.ink_dim, spx(15.))),
                    )
                    .child({
                        let toggle = self.cfg.dictation.mode == crate::config::DictationMode::Toggle;
                        mic_button("mic-wiki-chat", &theme, self.dictating, spx(32.), cx.listener(move |this, _, window, cx| {
                            if toggle {
                                let on = !this.dictating;
                                this.set_dictating(on, cx);
                                if on { let _ = super::dictation_start(cx); } else { super::dictation_stop(cx); }
                            } else if !this.dictating {
                                this.set_dictating(true, cx);
                                let _ = super::dictation_start(cx);
                            }
                            let _ = window;
                        }), cx.listener(move |this, _, _, cx| {
                            if !toggle && this.dictating {
                                this.set_dictating(false, cx);
                                super::dictation_stop(cx);
                            }
                        }))
                    })
                    .child(
                        button("wiki-chat-send", &theme, ButtonKind::Primary)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_chat_input(cx)))
                            .child(icon(icon_send(), theme.accent_ink, spx(15.))),
                    ),
            )
            .when(!self.partial.is_empty(), |d| {
                d.child(div().px_3().pb_2().text_size(tpx(12.)).italic().text_color(theme.ink_faint).child(format!(" {}…", self.partial)))
            })
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        let mut inner: Vec<gpui::AnyElement> = Vec::new();
        let explain_active = self.panel == Panel::Explain;
        inner.push(
            div()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme.line)
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("wiki-tab-explain")
                        .px_2()
                        .py(spx(5.))
                        .rounded(spx(6.))
                        .cursor(CursorStyle::PointingHand)
                        .text_size(tpx(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(explain_active, |d| d.bg(theme.paper2).text_color(theme.ink))
                        .when(!explain_active, |d| d.text_color(theme.ink_faint).hover(|st| st.text_color(theme.ink)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.panel = Panel::Explain;
                            cx.notify();
                        }))
                        .child(icon(icon_chat(), if explain_active { theme.ink } else { theme.ink_faint }, spx(14.)))
                        .child(tr("Объяснение")),
                )
                .child(
                    div()
                        .id("wiki-tab-content")
                        .px_2()
                        .py(spx(5.))
                        .rounded(spx(6.))
                        .cursor(CursorStyle::PointingHand)
                        .text_size(tpx(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(!explain_active, |d| d.bg(theme.paper2).text_color(theme.ink))
                        .when(explain_active, |d| d.text_color(theme.ink_faint).hover(|st| st.text_color(theme.ink)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.panel = Panel::Content;
                            cx.notify();
                        }))
                        .child(icon(icon_book(), if !explain_active { theme.ink } else { theme.ink_faint }, spx(14.)))
                        .child(tr("Содержание")),
                )
                .into_any_element(),
        );
        match self.panel {
            Panel::Explain => {
                inner.push(self.render_chat(cx).into_any_element());
            }
            Panel::Content => {
                let headings = self.headings();
                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                if headings.is_empty() {
                    rows.push(div().text_size(tpx(13.)).text_color(theme.ink_faint).child(tr("В статье пока нет заголовков.")).into_any_element());
                }
                for (level, title) in headings {
                    let indent = spx((level.saturating_sub(1) as f32) * 12.);
                    rows.push(
                        div()
                            .pl(indent)
                            .py(spx(4.))
                            .text_size(tpx(if level <= 1 { 13.5 } else { 12.5 }))
                            .font_weight(if level <= 1 { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL })
                            .text_color(if level <= 1 { theme.ink } else { theme.ink_dim })
                            .child(title)
                            .into_any_element(),
                    );
                }
                inner.push(
                    div()
                        .id("wiki-outline")
                        .flex_1()
                        .min_h(gpui::px(0.))
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .p_4()
                        .flex()
                        .flex_col()
                        .children(rows)
                        .into_any_element(),
                );
            }
        }
        div()
            .w(spx(380.))
            .flex_shrink_0()
            .h_full()
            .border_l_1()
            .border_color(theme.line)
            .bg(theme.paper)
            .flex()
            .flex_col()
            .children(inner)
    }
}

use super::scale::{spx, tpx};

impl Render for WikiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        self.math.set_figure_dir(wiki::figures_dir());
        self.narrow = window.viewport_size().width < Theme::compact_width();
        let narrow = self.narrow;
        if self.chat_follow {
            self.chat_scroll.scroll_to_bottom();
            self.chat_follow = false;
        }
        let content = self.content.clone();
        let busy = self.busy;
        let activity = self.activity.clone();
        div()
            .id("wiki-view")
            .size_full()
            .bg(theme.paper)
            .text_color(theme.ink)
            .font_family(super::theme::FONT)
            .track_focus(&self.focus)
            .key_context("WikiView")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.handle_view_key(event, window, cx)))
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w(gpui::px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(div().w_full().flex().justify_center().child(div().w_full().max_w(spx(900.)).flex().flex_col().child(self.render_header(cx))))
                    .child(
                        div()
                            .id("wiki-article-scroll")
                            .w_full()
                            .flex_1()
                            .min_h(gpui::px(0.))
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .w_full()
                                    .max_w(spx(900.))
                                    .mx_auto()
                                    .py_6()
                                    .px_6()
                                    .flex()
                                    .flex_col()
                                    .when(content.is_empty() && busy, |d| d.child(activity_status(&activity, &theme)))
                                    .when(!content.is_empty(), |d| d.children(render(&content, &theme, &self.math, cx)))
                                    .when(!content.is_empty() && busy, |d| d.child(div().my(spx(8.)).child(activity_status(&activity, &theme)))),
                            ),
                    ),
            )
            .when(self.show_panel && !narrow, |d| d.child(self.render_panel(cx)))
    }
}
