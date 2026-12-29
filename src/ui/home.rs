//! Home screen: a large prompt for a new topic plus recent sessions.

use gpui::{div, App, AppContext, Context, CursorStyle, EventEmitter, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder};
use crate::lang::{tr, trf};

use super::theme::Theme;
use super::widgets::{button, icon, icon_paperclip, icon_send, icon_x, mic_button, ButtonKind, TextField};
use super::{AppMode, scale::spx, tpx};
use crate::store::SessionSummary;

pub enum HomeEvent {
    Start { topic: String, files: Vec<std::path::PathBuf> },
    /// Open a research chat to decide where to start (broad area as the text).
    Explore { topic: String, files: Vec<std::path::PathBuf> },
    CreateWiki { query: String, files: Vec<std::path::PathBuf> },
    SetMode(AppMode),
    Open(SessionSummary),
    OpenSettings,
}

pub const STUDY_PLACEHOLDER: &str = "Например: линейная алгебра для машинного обучения";
pub const WIKI_PLACEHOLDER: &str = "Введите интересующую Вас тему и на каком уровне её исследовать";

pub struct HomeView {
    pub prompt: gpui::Entity<TextField>,
    pub sessions: Vec<SessionSummary>,
    pub configured: bool,
    pub dictating: bool,
    pub toggle_dictation: bool,
    pub mode: AppMode,
    /// Files attached to the next start (queued as chips under the input).
    pub attachments: Vec<std::path::PathBuf>,
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub fn new(sessions: Vec<SessionSummary>, configured: bool, toggle_dictation: bool, mode: AppMode, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let placeholder = if mode == AppMode::Wiki { WIKI_PLACEHOLDER } else { STUDY_PLACEHOLDER };
        let prompt = cx.new(|cx| {
            let mut f = TextField::new(cx, placeholder);
            f.on_submit = Some(Box::new({
                move |text, _window, cx| {
                    let text = text.to_string();
                    let _ = view.update(cx, |v, cx| v.start_with(&text, cx));
                }
            }));
            // Wraps and grows with the text instead of painting beyond the field.
            f.multi_line = true;
            f.font_size = tpx(16.);
            f
        });
        cx.observe(&prompt, |_, _, cx| cx.notify()).detach();
        Self { prompt, sessions, configured, dictating: false, toggle_dictation, mode, attachments: Vec::new() }
    }

    pub fn set_mode(&mut self, mode: AppMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        let placeholder = if mode == AppMode::Wiki { WIKI_PLACEHOLDER } else { STUDY_PLACEHOLDER };
        self.prompt.update(cx, |f, cx| {
            f.placeholder = placeholder.to_string();
            f.clear(cx);
        });
        cx.notify();
    }

    /// Pick files to attach; they are queued and sent with the next start.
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
                v.attachments.extend(list);
                cx.notify();
            });
        })
        .detach();
    }

    /// Start from the prompt field (button click; the field is not being updated here).
    pub fn start(&mut self, cx: &mut Context<Self>) {
        let text = self.prompt.read(cx).text.clone();
        self.start_with(&text, cx);
    }

    pub fn start_with(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if self.mode == AppMode::Wiki {
            if text.is_empty() && self.attachments.is_empty() {
                return;
            }
            let files = std::mem::take(&mut self.attachments);
            cx.emit(HomeEvent::CreateWiki { query: text, files });
        } else {
            if text.is_empty() && self.attachments.is_empty() {
                return;
            }
            let files = std::mem::take(&mut self.attachments);
            cx.emit(HomeEvent::Start { topic: text, files });
        }
        // Clear the prompt once the current update finishes: `on_submit` runs while the
        // field itself is being updated, so it cannot be cleared synchronously.
        let prompt = self.prompt.clone();
        cx.spawn(async move |_, cx| {
            prompt.update(cx, |f, cx| f.clear(cx));
        })
        .detach();
    }

    /// The "discuss the topic choice" link: open a research chat. Typed text (if any)
    /// travels along; an empty prompt opens a chat where the learner writes themselves.
    fn explore_link(&mut self, cx: &mut Context<Self>) {
        if self.mode == AppMode::Wiki {
            return;
        }
        let topic = self.prompt.read(cx).text.trim().to_string();
        let files = std::mem::take(&mut self.attachments);
        cx.emit(HomeEvent::Explore { topic, files });
        let prompt = self.prompt.clone();
        cx.spawn(async move |_, cx| {
            prompt.update(cx, |f, cx| f.clear(cx));
        })
        .detach();
    }

    pub fn append_dictation(&mut self, text: &str, cx: &mut Context<Self>) {
        self.prompt.update(cx, |f, cx| {
            if !f.text.is_empty() && !f.text.ends_with(' ') {
                f.text.push(' ');
            }
            f.text.push_str(text);
            f.set_text(&f.text.clone(), cx);
        });
    }

    fn theme(&self, cx: &App) -> Theme {
        cx.global::<super::ThemeGlobal>().0.clone()
    }

}

/// "сегодня в 14:30" / "вчера" / "5 декабря" (with the year when it differs).
fn updated_label(at: chrono::DateTime<chrono::Utc>) -> String {
    use chrono::Datelike;
    const MONTHS: [&str; 12] = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
    let local = at.with_timezone(&chrono::Local);
    let now = chrono::Local::now();
    if local.date_naive() == now.date_naive() {
        return trf("сегодня в {}", &[&local.format("%H:%M")]);
    }
    if local.date_naive() == now.date_naive() - chrono::Duration::days(1) {
        return tr("вчера");
    }
    let month = tr(MONTHS[local.month0() as usize]);
    if local.year() == now.year() {
        format!("{} {}", local.day(), month)
    } else {
        format!("{} {} {}", local.day(), month, local.year())
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        let narrow = window.viewport_size().width < Theme::compact_width();
        let has_text = !self.prompt.read(cx).is_empty();
        let wiki = self.mode == AppMode::Wiki;
        let mic_active = self.dictating;
        let toggle = self.toggle_dictation;
        let sessions = self.sessions.clone();

        let mut recent: Vec<gpui::AnyElement> = Vec::new();
        for (i, s) in sessions.iter().take(8).enumerate() {
            let session = s.clone();
            let phase = tr(crate::store::phase_label(s.phase));
            // The phase is already shown on the right; before a plan exists the subtitle
            // shows when the topic was last touched instead of repeating the phase.
            let progress = if s.total > 0 { trf("{} из {} узлов", &[&s.done, &s.total]) } else { trf("обновлена {}", &[&updated_label(s.updated)]) };
            recent.push(
                div()
                    .id(gpui::ElementId::Name(format!("recent-{i}").into()))
                    .px_4()
                    .py_3()
                    .rounded(Theme::radius_sm())
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.card)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|st| st.bg(theme.paper2))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(HomeEvent::Open(session.clone()))))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            // Without this a long title keeps the column at its content
                            // width and overflows the card instead of wrapping.
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(tpx(14.5)).line_height(tpx(19.)).text_color(theme.ink).child(s.title.clone()))
                            .child(div().text_size(tpx(12.)).line_height(tpx(16.)).text_color(theme.ink_faint).child(progress)),
                    )
                    .child(div().flex_shrink_0().text_size(tpx(12.)).line_height(tpx(16.)).text_color(theme.ink_dim).child(phase.to_string()))
                    .into_any_element(),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.paper)
            .child(
                div()
                    .id("home-scroll")
                    .flex_1()
                    .min_h(spx(0.))
                    .w_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(spx(760.))
                            .my_auto()
                            .px(if narrow { spx(20.) } else { spx(32.) })
                            .py(spx(32.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_5()
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .p_1()
                                    .rounded(Theme::radius_sm())
                                    .border_1()
                                    .border_color(theme.line)
                                    .bg(theme.paper2)
                                    .child(
                                        div()
                                            .id("mode-study")
                                            .px_3()
                                            .py(spx(5.))
                                            .rounded(spx(6.))
                                            .cursor(CursorStyle::PointingHand)
                                            .text_size(tpx(12.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .when(!wiki, |d| d.bg(theme.ink).text_color(theme.paper))
                                            .when(wiki, |d| d.text_color(theme.ink_dim).hover(|st| st.text_color(theme.ink)))
                                            .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::SetMode(AppMode::Study))))
                                            .child(tr("Обучение")),
                                    )
                                    .child(
                                        div()
                                            .id("mode-wiki")
                                            .px_3()
                                            .py(spx(5.))
                                            .rounded(spx(6.))
                                            .cursor(CursorStyle::PointingHand)
                                            .text_size(tpx(12.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .when(wiki, |d| d.bg(theme.ink).text_color(theme.paper))
                                            .when(!wiki, |d| d.text_color(theme.ink_dim).hover(|st| st.text_color(theme.ink)))
                                            .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::SetMode(AppMode::Wiki))))
                                            .child(tr("Вики")),
                                    ),
                            )
                            .child(div().w_full().text_center().text_size(tpx(if narrow { 28. } else { 36. })).line_height(tpx(if narrow { 34. } else { 42. })).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).child(if wiki { tr("Что хотите узнать?") } else { tr("Что хотите изучить?") }))
                            .when(!self.configured, |d| {
                                d.child(
                                    div()
                                        .id("setup-cta")
                                        .w_full()
                                        .p_4()
                                        .rounded(Theme::radius())
                                        .border_1()
                                        .border_color(theme.line2)
                                        .bg(theme.paper2)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|st| st.bg(theme.card))
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::OpenSettings)))
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(div().flex_1().min_w_0().text_size(tpx(14.)).text_color(theme.ink).child(tr("Сначала добавьте провайдера с OpenAI-совместимым API и укажите модель.")))
                                        .child(div().text_size(tpx(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.ink).child(tr("Настроить →"))),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .p_2()
                                    .pl_5()
                                    .rounded(Theme::radius())
                                    .border_1()
                                    .border_color(theme.line2)
                                    .bg(theme.card)
                                    .shadow_sm()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(div().flex_1().min_w(spx(120.)).child(self.prompt.clone()))
                                    .child(
                                        div()
                                            .id("home-attach")
                                            .size(spx(40.))
                                            .rounded(Theme::radius_sm())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor(CursorStyle::PointingHand)
                                            .text_color(theme.ink_dim)
                                            .hover(|st| st.bg(theme.paper2))
                                            .on_click(cx.listener(|this, _, _, cx| this.attach_files(cx)))
                                            .child(icon(icon_paperclip(), theme.ink_dim, spx(17.))),
                                    )
                                    .child(mic_button("home-mic", &theme, mic_active, spx(40.), cx.listener(move |this, _, _window, cx| {
                                        if toggle {
                                            let on = !this.dictating;
                                            this.dictating = on;
                                            if on { let _ = super::dictation_start(cx); } else { super::dictation_stop(cx) }
                                        } else if !this.dictating {
                                            this.dictating = true;
                                            let _ = super::dictation_start(cx);
                                        }
                                        cx.notify();
                                    }), cx.listener(move |this, _, _, cx| {
                                        if !toggle && this.dictating {
                                            this.dictating = false;
                                            super::dictation_stop(cx);
                                            cx.notify();
                                        }
                                    })))
                                    .child(button("start", &theme, if has_text || !self.attachments.is_empty() { ButtonKind::Primary } else { ButtonKind::Outline }).on_click(cx.listener(|this, _, _, cx| this.start(cx))).child(icon(icon_send(), if has_text || !self.attachments.is_empty() { theme.accent_ink } else { theme.ink_faint }, spx(15.))).child(if wiki { tr("Создать статью") } else { tr("Начать") })),
                            )
                            .when(!self.attachments.is_empty(), |d| {
                                d.child(div().w_full().flex().flex_wrap().gap_2().children(
                                    self.attachments.iter().enumerate().map(|(i, path)| {
                                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                                        div()
                                            .id(gpui::ElementId::Name(format!("home-attachment-{i}").into()))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .px_2()
                                            .py(spx(3.))
                                            .rounded(Theme::radius_sm())
                                            .border_1()
                                            .border_color(theme.line2)
                                            .bg(theme.paper2)
                                            .text_size(tpx(12.))
                                            .text_color(theme.ink_dim)
                                            .child(icon(icon_paperclip(), theme.ink_dim, spx(12.)))
                                            .child(name)
                                            .child(
                                                div()
                                                    .id(gpui::ElementId::Name(format!("home-attachment-remove-{i}").into()))
                                                    .cursor(CursorStyle::PointingHand)
                                                    .hover(|st| st.text_color(theme.ink))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.attachments.remove(i);
                                                        cx.notify();
                                                    }))
                                                    .child(icon(icon_x(), theme.ink_faint, spx(11.))),
                                            )
                                            .into_any_element()
                                    })
                                ))
                            })
                            .when(!wiki, |d| {
                                d.child(
                                    // A quiet link under the input: research chat instead of a straight start.
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_center()
                                        .gap_1()
                                        .text_size(tpx(13.))
                                        .text_color(theme.ink_faint)
                                        .child(tr("Или, если не уверены —"))
                                        .child(
                                            div()
                                                .id("home-explore-link")
                                                .cursor(CursorStyle::PointingHand)
                                                .text_color(theme.ink_dim)
                                                .underline()
                                                .hover(|st| st.text_color(theme.ink))
                                                .on_click(cx.listener(|this, _, _, cx| this.explore_link(cx)))
                                                .child(tr("обсудите выбор темы с LLM")),
                                        ),
                                )
                            })
                            .when(!wiki && !recent.is_empty(), |d| {
                                d.child(div().w_full().mt_4().text_size(tpx(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink_faint).child(tr("НЕДАВНИЕ ТЕМЫ")))
                                    .child(div().w_full().flex().flex_col().gap_2().children(recent))
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .px(if narrow { spx(20.) } else { spx(32.) })
                    .pb(spx(18.))
                    .pt(spx(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .when(wiki, |d| {
                        d.child(div().w_full().text_center().text_size(tpx(12.)).line_height(tpx(17.)).text_color(theme.ink_faint).child(tr("Готовые статьи появятся в списке слева. Внутри статьи можно задать уточняющий вопрос — пояснение добавится в статью.")))
                    })
                    .child(div().w_full().text_center().text_size(tpx(12.)).text_color(theme.ink_faint).child(if wiki {
                        tr("Статьи сохраняются в ~/.learningharness/wiki как Markdown — их можно открыть в Obsidian и экспортировать в PDF.")
                    } else {
                        tr("Сессии сохраняются в ~/.learningharness/sessions как Markdown — их можно открыть в Obsidian.")
                    })),
            )
    }
}
