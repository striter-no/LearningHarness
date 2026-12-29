//! Application shell: window root, sidebar with sessions, screen routing, shared globals
//! (theme, config, math cache, dictation worker) and the tokio runtime used for HTTP.

pub mod home;
pub mod markdown_view;
pub mod selection;
pub mod session;
pub mod wiki;
pub mod settings;
pub mod theme;
pub mod highlight;
pub mod scale;
pub mod widgets;

use crate::audio::{Dictation, DictationEvent};
use crate::config::Config;
use crate::store::{self, SessionSummary};
use crate::wiki as wiki_store;
use crate::wiki::WikiSummary;
use futures::StreamExt;
use gpui::{
    div, size, AnimationExt, App, AppContext, Bounds, Context, CursorStyle, Entity, Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Window, WindowAppearance, WindowBounds, WindowOptions, prelude::FluentBuilder,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use home::{HomeEvent, HomeView};
use markdown_view::MathCache;
use session::{SessionEvent, SessionView};
use settings::{SettingsEvent, SettingsView};
use wiki::{WikiEvent, WikiView};
use theme::Theme;
use widgets::{button, icon, icon_exam, icon_moon, icon_plus, icon_practice, icon_settings, icon_sun, icon_trash, ButtonKind, TextField};
use scale::{spx, tpx};
use crate::lang::{tr, trf};

pub struct ThemeGlobal(pub Theme);
impl Global for ThemeGlobal {}

pub struct ConfigGlobal(pub Rc<RefCell<Config>>);
impl Global for ConfigGlobal {}

pub struct MathGlobal(pub Arc<MathCache>);
impl Global for MathGlobal {}

pub struct DictationGlobal(pub Dictation);
impl Global for DictationGlobal {}

/// Dictation pipeline state. Stored as a variant (not a translated string) so the
/// status line re-translates when the interface language changes.
#[derive(Clone, Debug, PartialEq)]
pub enum DictationStatus {
    /// The speech model (~40 MB) downloads on the first microphone press.
    Idle,
    Downloading { done: u64, total: u64 },
    Loading,
    Ready,
    Failed(String),
}

impl DictationStatus {
    pub fn text(&self) -> String {
        match self {
            Self::Idle => tr("Модель распознавания (~40 МБ) загрузится при первом нажатии на микрофон"),
            Self::Downloading { done, total } if *total > 0 => trf("Скачиваю модель распознавания: {} / {} КБ", &[&(done / 1024), &(total / 1024)]),
            Self::Downloading { done, total: _ } => trf("Скачиваю модель распознавания: {} КБ", &[&(done / 1024)]),
            Self::Loading => tr("Загружаю модель распознавания…"),
            Self::Ready => tr("Готово: распознавание на устройстве (tinyasr)"),
            Self::Failed(e) => e.clone(),
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }
}

pub struct DictationStatusGlobal(pub DictationStatus);
impl Global for DictationStatusGlobal {}

pub struct RefreshGlobal(pub bool);
impl Global for RefreshGlobal {}

pub fn tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime"))
}

pub fn dictation_start(cx: &App) -> Result<(), String> {
    cx.global::<DictationGlobal>().0.clone().start()
}

pub fn dictation_stop(cx: &App) {
    let _ = cx.global::<DictationGlobal>().0.clone().stop();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMode {
    Study,
    Wiki,
}

enum Screen {
    Home,
    Session,
    Wiki,
}

pub struct AppView {
    cfg: Rc<RefCell<Config>>,
    screen: Screen,
    mode: AppMode,
    sessions: Vec<SessionSummary>,
    articles: Vec<WikiSummary>,
    filter: Entity<TextField>,
    home: Entity<HomeView>,
    settings: Option<Entity<SettingsView>>,
    session: Option<Entity<SessionView>>,
    wiki: Option<Entity<WikiView>>,
    /// Wiki views left running in the background while the learner navigates away.
    background_wikis: Vec<Entity<WikiView>>,
    toast: Option<Toast>,
    next_toast_id: u64,
    /// Right-click menu on a session in the left sidebar.
    context_menu: Option<ContextMenu>,
    /// Right-click menu on a wiki article in the left sidebar.
    article_menu: Option<ArticleMenu>,
    /// In-app confirmation modal for deleting a session or a wiki article.
    delete_confirm: Option<DeleteTarget>,
    /// The learner collapsed the sidebar to the icon rail.
    sidebar_collapsed: bool,
}

struct Toast {
    text: String,
    id: u64,
    error: bool,
}

#[derive(Clone)]
struct ContextMenu {
    dir: std::path::PathBuf,
    title: String,
    x: gpui::Pixels,
    y: gpui::Pixels,
}

#[derive(Clone)]
struct ArticleMenu {
    slug: String,
    title: String,
    x: gpui::Pixels,
    y: gpui::Pixels,
}

#[derive(Clone)]
enum DeleteTarget {
    Session { dir: std::path::PathBuf, title: String },
    Article { slug: String, title: String },
}

#[derive(Clone, Copy)]
enum SessionAction {
    Practice,
    Exam,
}

pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        include_bytes!("../../assets/fonts/Inter-Regular.ttf").as_slice().into(),
        include_bytes!("../../assets/fonts/Inter-Medium.ttf").as_slice().into(),
        include_bytes!("../../assets/fonts/Inter-SemiBold.ttf").as_slice().into(),
        include_bytes!("../../assets/fonts/Inter-Bold.ttf").as_slice().into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice().into(),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        log::error!("failed to load fonts: {e}");
    }
}

impl AppView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let config = Config::load().unwrap_or_else(|e| {
            log::error!("config: {e}; starting with defaults");
            Config::default()
        });
        let cfg = Rc::new(RefCell::new(config));
        scale::set_scale(cfg.borrow().ui.scale, cfg.borrow().ui.font_scale);
        crate::lang::set_lang(&cfg.borrow().language);
        cx.set_global(ConfigGlobal(cfg.clone()));
        cx.set_global(MathGlobal(Arc::new(MathCache::default())));
        cx.set_global(DictationStatusGlobal(DictationStatus::Idle));
        cx.set_global(RefreshGlobal(false));

        // Dictation worker; its events are pumped back onto the UI thread.
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<DictationEvent>();
        let dictation = Dictation::spawn(cfg.borrow().dictation.clone(), tx);
        cx.set_global(DictationGlobal(dictation));

        let sessions = store::Store::list();
        let articles = wiki_store::list_articles();
        let filter = cx.new(|cx| {
            let f = TextField::new(cx, "Поиск по темам");
            f
        });
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        let home = cx.new(|cx| HomeView::new(sessions.clone(), cfg.borrow().is_configured(), cfg.borrow().dictation.mode == crate::config::DictationMode::Toggle, AppMode::Study, cx));
        cx.observe(&home, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&home, |this, _, event, cx| match event {
            HomeEvent::Start { topic, files } => this.create_session(topic.clone(), false, files.clone(), cx),
            HomeEvent::Explore { topic, files } => this.create_session(topic.clone(), true, files.clone(), cx),
            HomeEvent::CreateWiki { query, files } => this.create_wiki(query.clone(), files.clone(), cx),
            HomeEvent::SetMode(mode) => this.set_mode(*mode, cx),
            HomeEvent::Open(summary) => this.open_session(summary.dir.clone(), cx),
            HomeEvent::OpenSettings => this.open_settings(cx),
        })
        .detach();

        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this.update(cx, |app, cx| app.on_dictation(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let theme = Theme::light();
        cx.set_global(ThemeGlobal(theme));
        Self { cfg, screen: Screen::Home, mode: AppMode::Study, sessions, articles, filter, home, settings: None, session: None, wiki: None, background_wikis: Vec::new(), toast: None, next_toast_id: 0, context_menu: None, article_menu: None, delete_confirm: None, sidebar_collapsed: false }
    }

    fn push_toast(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        self.next_toast_id = self.next_toast_id.wrapping_add(1);
        let id = self.next_toast_id;
        self.toast = Some(Toast { text, id, error });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(4_560)).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast.as_ref().is_some_and(|t| t.id == id) {
                    app.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_dictation(&mut self, event: DictationEvent, cx: &mut Context<Self>) {
        match event {
            DictationEvent::Committed(text) => {
                let text = text.trim();
                if text.is_empty() {
                    return;
                }
                match (&self.screen, &self.session, &self.wiki) {
                    (Screen::Session, Some(view), _) => view.update(cx, |v, cx| v.dictation_text(text, cx)),
                    (Screen::Wiki, _, Some(view)) => view.update(cx, |v, cx| v.dictation_text(text, cx)),
                    _ => self.home.update(cx, |h, cx| h.append_dictation(text, cx)),
                }
            }
            DictationEvent::Partial(text) => {
                if let Some(view) = &self.session {
                    if matches!(self.screen, Screen::Session) {
                        view.update(cx, |v, cx| v.dictation_partial(&text, cx));
                    }
                }
                if let Some(view) = &self.wiki {
                    if matches!(self.screen, Screen::Wiki) {
                        view.update(cx, |v, cx| v.dictation_partial(&text, cx));
                    }
                }
            }
            DictationEvent::Recording(on) => {
                if let Some(view) = &self.session {
                    if matches!(self.screen, Screen::Session) {
                        view.update(cx, |v, cx| v.set_dictating(on, cx));
                    }
                }
                if let Some(view) = &self.wiki {
                    if matches!(self.screen, Screen::Wiki) {
                        view.update(cx, |v, cx| v.set_dictating(on, cx));
                    }
                }
                if matches!(self.screen, Screen::Home) {
                    self.home.update(cx, |h, cx| {
                        h.dictating = on;
                        cx.notify();
                    });
                }
            }
            DictationEvent::EndOfTurn => {}
            DictationEvent::Download(done, total) => {
                cx.set_global(DictationStatusGlobal(DictationStatus::Downloading { done, total }));
            }
            DictationEvent::Loading => cx.set_global(DictationStatusGlobal(DictationStatus::Loading)),
            DictationEvent::ModelsReady => cx.set_global(DictationStatusGlobal(DictationStatus::Ready)),
            DictationEvent::Error(e) => {
                cx.set_global(DictationStatusGlobal(DictationStatus::Failed(e.clone())));
                self.push_toast(e, true, cx);
            }
        }
        cx.notify();
    }

    fn refresh_sessions(&mut self) {
        self.sessions = store::Store::list();
    }

    fn create_session(&mut self, topic: String, explore: bool, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if !self.cfg.borrow().is_configured() {
            self.open_settings(cx);
            return;
        }
        let cfg = self.cfg.borrow().clone();
        let result = if explore { crate::agent::Engine::create_exploration(&topic, &cfg) } else { crate::agent::Engine::create(&topic, &cfg) };
        match result {
            Ok(mut engine) => {
                // Attached files travel into the fresh session; images ride with a
                // user message so vision models see them right away.
                let mut images: Vec<String> = Vec::new();
                let mut errors: Vec<String> = Vec::new();
                for file in &files {
                    match engine.ingest_file(file) {
                        Ok(crate::agent::Ingested::Image { name }) => images.push(name),
                        Ok(_) => {}
                        Err(e) => errors.push(e),
                    }
                }
                if !images.is_empty() {
                    let _ = engine.send_user_text_with(&format!("📎 {}", images.join(", ")), &images);
                }
                if let Some(e) = errors.into_iter().next() {
                    self.push_toast(trf("Не удалось обработать файл: {}", &[&e]), true, cx);
                }
                let view = cx.new(|cx| SessionView::new(engine, self.cfg.borrow().clone(), cx));
                self.attach_session(view.clone(), cx);
                self.screen = Screen::Session;
                self.refresh_sessions();
                // A new session starts (probe or exploration chat) straight away.
                view.update(cx, |v, cx| v.run(cx));
                cx.notify();
            }
            Err(e) => self.push_toast(e, true, cx),
        }
    }

    /// Ask before deleting: session files are removed for good (styled in-app modal).
    fn confirm_delete_session(&mut self, dir: std::path::PathBuf, cx: &mut Context<Self>) {
        let title = self
            .sessions
            .iter()
            .find(|s| s.dir == dir)
            .map(|s| s.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| dir.file_name().and_then(|n| n.to_str()).unwrap_or("сессия").to_string());
        self.context_menu = None;
        self.article_menu = None;
        self.delete_confirm = Some(DeleteTarget::Session { dir, title });
        cx.notify();
    }

    fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.delete_confirm = None;
        cx.notify();
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        match self.delete_confirm.take() {
            Some(DeleteTarget::Session { dir, .. }) => self.delete_session(dir, cx),
            Some(DeleteTarget::Article { slug, .. }) => self.delete_article(slug, cx),
            None => {}
        }
        cx.notify();
    }

    fn delete_session(&mut self, dir: std::path::PathBuf, cx: &mut Context<Self>) {
        let is_open = self.session.as_ref().map(|v| v.read(cx).engine.dir == dir).unwrap_or(false);
        let _ = std::fs::remove_dir_all(&dir);
        if is_open {
            self.session = None;
            self.go_home(cx);
        } else {
            self.refresh_sessions();
            let sessions = self.sessions.clone();
            let configured = self.cfg.borrow().is_configured();
            self.home.update(cx, |h, _| {
                h.sessions = sessions;
                h.configured = configured;
            });
        }
        cx.notify();
    }

    fn refresh_wiki(&mut self) {
        self.articles = wiki_store::list_articles();
    }

    fn set_mode(&mut self, mode: AppMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.screen = Screen::Home;
        self.context_menu = None;
        self.article_menu = None;
        self.refresh_wiki();
        let placeholder = if mode == AppMode::Wiki { "Поиск по статьям" } else { "Поиск по темам" };
        self.filter.update(cx, |f, cx| {
            f.placeholder = placeholder.to_string();
            f.clear(cx);
        });
        let sessions = self.sessions.clone();
        let configured = self.cfg.borrow().is_configured();
        self.home.update(cx, |h, cx| {
            h.sessions = sessions;
            h.configured = configured;
            h.set_mode(mode, cx);
        });
        cx.notify();
    }

    fn retain_background_wiki(&mut self, cx: &App) {
        if let Some(old) = &self.wiki {
            if old.read(cx).is_busy() {
                let old = old.clone();
                self.background_wikis.push(old);
                self.wiki = None;
            }
        }
    }

    fn create_wiki(&mut self, query: String, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if !self.cfg.borrow().is_configured() {
            self.open_settings(cx);
            return;
        }
        self.retain_background_wiki(cx);
        let cfg = self.cfg.borrow().clone();
        let view = cx.new(|cx| WikiView::new_generate(cfg, query, files, cx));
        self.attach_wiki(view, cx);
        self.refresh_wiki();
        self.screen = Screen::Wiki;
        cx.notify();
    }

    fn open_wiki(&mut self, slug: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.article_menu = None;
        if let Some(view) = &self.wiki {
            if view.read(cx).slug() == Some(slug.as_str()) {
                self.screen = Screen::Wiki;
                cx.notify();
                return;
            }
        }
        self.retain_background_wiki(cx);
        let cfg = self.cfg.borrow().clone();
        let view = cx.new(|cx| WikiView::new_open(cfg, &slug, cx));
        self.attach_wiki(view, cx);
        self.screen = Screen::Wiki;
        cx.notify();
    }

    fn attach_wiki(&mut self, view: Entity<WikiView>, cx: &mut Context<Self>) {
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&view, |this, _, event, cx| match event {
            WikiEvent::Left => this.go_home(cx),
            WikiEvent::Toast(text) => this.push_toast(text.clone(), true, cx),
            WikiEvent::Info(text) => this.push_toast(text.clone(), false, cx),
            WikiEvent::Saved(slug) => {
                if let Some(current) = &this.wiki {
                    if current.read(cx).slug() == Some(slug.as_str()) && !current.read(cx).is_busy() {
                        current.update(cx, |v, cx| v.reload(cx));
                    }
                }
                this.refresh_wiki();
                this.background_wikis.retain(|w| w.read(cx).is_busy());
                cx.notify();
            }
        })
        .detach();
        self.wiki = Some(view);
    }

    fn open_session_view(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) -> Option<Entity<SessionView>> {
        if let Some(view) = &self.session {
            if view.read(cx).engine.dir == dir {
                // Returning to a session that is still alive must switch the screen back,
                // otherwise clicking it from Home/Sidebar appears to do nothing.
                self.screen = Screen::Session;
                return Some(view.clone());
            }
        }
        let cfg = self.cfg.borrow().clone();
        match crate::agent::Engine::open(dir, &cfg) {
            Ok(engine) => {
                let view = cx.new(|cx| SessionView::new(engine, self.cfg.borrow().clone(), cx));
                self.attach_session(view.clone(), cx);
                self.screen = Screen::Session;
                Some(view)
            }
            Err(e) => {
                self.push_toast(trf("Не удалось открыть сессию: {}", &[&e]), true, cx);
                None
            }
        }
    }

    fn open_session(&mut self, dir: std::path::PathBuf, cx: &mut Context<Self>) {
        self.context_menu = None;
        if let Some(view) = self.open_session_view(&dir, cx) {
            // While exploring, measuring or planning the model drives the turn; resume it automatically.
            if matches!(view.read(cx).engine.state.phase, crate::agent::Phase::Explore | crate::agent::Phase::Probe | crate::agent::Phase::Plan) && view.read(cx).engine.state.pending.is_none() {
                view.update(cx, |v, cx| v.run(cx));
            }
            cx.notify();
        }
    }

    fn start_session_action(&mut self, dir: std::path::PathBuf, action: SessionAction, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(view) = self.open_session_view(&dir, cx) else { return };
        view.update(cx, |v, cx| {
            v.cancel(cx);
            match action {
                SessionAction::Practice => v.start_practice(cx),
                SessionAction::Exam => v.start_exam(cx),
            }
        });
        self.refresh_sessions();
        self.screen = Screen::Session;
        cx.notify();
    }

    fn open_context_menu(&mut self, dir: std::path::PathBuf, title: String, x: gpui::Pixels, y: gpui::Pixels, cx: &mut Context<Self>) {
        self.article_menu = None;
        self.context_menu = Some(ContextMenu { dir, title, x, y });
        cx.notify();
    }

    fn open_article_menu(&mut self, slug: String, title: String, x: gpui::Pixels, y: gpui::Pixels, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.article_menu = Some(ArticleMenu { slug, title, x, y });
        cx.notify();
    }

    fn confirm_delete_article(&mut self, slug: String, title: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.article_menu = None;
        self.delete_confirm = Some(DeleteTarget::Article { slug, title });
        cx.notify();
    }

    fn delete_article(&mut self, slug: String, cx: &mut Context<Self>) {
        let _ = wiki_store::delete_article(&slug);
        self.background_wikis.retain(|w| w.read(cx).slug() != Some(slug.as_str()));
        if self.wiki.as_ref().is_some_and(|w| w.read(cx).slug() == Some(slug.as_str())) {
            self.wiki = None;
            if matches!(self.screen, Screen::Wiki) {
                self.go_home(cx);
            }
        }
        self.refresh_wiki();
        cx.notify();
    }

    fn attach_session(&mut self, view: Entity<SessionView>, cx: &mut Context<Self>) {
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&view, |this, _, event, cx| match event {
            SessionEvent::Left => this.go_home(cx),
            SessionEvent::OpenSettings => this.open_settings(cx),
            SessionEvent::Toast(text) => this.push_toast(text.clone(), true, cx),
        })
        .detach();
        self.session = Some(view);
    }

    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Home;
        self.context_menu = None;
        self.article_menu = None;
        self.refresh_sessions();
        self.refresh_wiki();
        let sessions = self.sessions.clone();
        let configured = self.cfg.borrow().is_configured();
        let mode = self.mode;
        self.home.update(cx, |h, cx| {
            h.sessions = sessions;
            h.configured = configured;
            h.set_mode(mode, cx);
        });
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let view = cx.new(|cx| SettingsView::new(self.cfg.clone(), cx));
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&view, |this, _, event: &SettingsEvent, cx| match event {
            SettingsEvent::Back => this.close_settings(cx),
        })
        .detach();
        self.settings = Some(view);
        cx.notify();
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings = None;
        // The settings may have changed what the session needs to know (models, language).
        if let Some(view) = &self.session {
            view.update(cx, |v, cx| v.refresh_config(cx));
        }
        self.refresh_sessions();
        cx.notify();
    }

    fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        use crate::config::Theme as P;
        let next = match self.cfg.borrow().theme {
            P::System => P::Light,
            P::Light => P::Dark,
            P::Dark => P::System,
        };
        self.cfg.borrow_mut().theme = next;
        if let Err(e) = self.cfg.borrow().save() {
            log::error!("save config: {e}");
        }
        cx.notify();
    }

    fn render_wiki_sidebar(&self, cx: &mut Context<Self>, compact: bool) -> gpui::AnyElement {
        let theme = cx.global::<ThemeGlobal>().0.clone();
        let query = self.filter.read(cx).text.to_lowercase();
        let rows: Vec<WikiSummary> = self
            .articles
            .iter()
            .filter(|a| query.is_empty() || a.title.to_lowercase().contains(&query))
            .take(200)
            .cloned()
            .collect();
        let current_slug = if matches!(self.screen, Screen::Wiki) { self.wiki.as_ref().and_then(|w| w.read(cx).slug().map(str::to_string)) } else { None };
        let mut items: Vec<gpui::AnyElement> = Vec::new();
        for a in rows {
            let active = current_slug.as_deref() == Some(a.slug.as_str());
            let slug = a.slug.clone();
            let ctx_slug = a.slug.clone();
            let ctx_title = a.title.clone();
            let date = a.updated.with_timezone(&chrono::Local).format("%d.%m.%Y").to_string();
            items.push(
                div()
                    .id(gpui::ElementId::Name(format!("article-{}", a.slug).into()))
                    .px_3()
                    .py(spx(9.))
                    .rounded(Theme::radius_sm())
                    .cursor(CursorStyle::PointingHand)
                    .border_l_2()
                    .border_color(if active { theme.ink } else { gpui::rgba(0x00000000) })
                    .when(active, |d| d.bg(theme.paper2))
                    .when(!active, |d| d.hover(|st| st.bg(theme.paper2)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.open_article_menu(ctx_slug.clone(), ctx_title.clone(), event.position.x, event.position.y, cx);
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_wiki(slug.clone(), cx)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(spx(2.))
                            .child(div().text_size(tpx(13.5)).line_height(tpx(18.)).text_color(theme.ink).when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD)).text_ellipsis().child(a.title.clone()))
                            .child(div().text_size(tpx(11.5)).text_color(theme.ink_faint).child(trf("обновлена {}", &[&date]))),
                    )
                    .into_any_element(),
            );
        }
        let mode = self.cfg.borrow().theme;
        let (theme_icon, theme_tip) = match mode {
            crate::config::Theme::System => (icon_sun(), tr("Системная тема")),
            crate::config::Theme::Light => (icon_sun(), tr("Светлая тема")),
            crate::config::Theme::Dark => (icon_moon(), tr("Тёмная тема")),
        };
        if compact {
            let mut rail: Vec<gpui::AnyElement> = Vec::new();
            for (i, a) in self.articles.iter().take(14).enumerate() {
                let slug = a.slug.clone();
                let ctx_slug = a.slug.clone();
                let ctx_title = a.title.clone();
                let letter = a.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                let active = current_slug.as_deref() == Some(a.slug.as_str());
                rail.push(
                    div()
                        .id(gpui::ElementId::Name(format!("rail-article-{i}").into()))
                        .size(spx(30.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(tpx(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .when(active, |d| d.bg(theme.ink).text_color(theme.paper))
                        .when(!active, |d| d.text_color(theme.ink_dim).bg(theme.paper2).hover(|st| st.bg(theme.line)))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.open_article_menu(ctx_slug.clone(), ctx_title.clone(), event.position.x, event.position.y, cx);
                            cx.stop_propagation();
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_wiki(slug.clone(), cx)))
                        .child(letter)
                        .into_any_element(),
                );
            }
            return div()
                .w(Theme::rail_width())
                .flex_shrink_0()
                .h_full()
                .border_r_1()
                .border_color(theme.line)
                .bg(theme.paper2.opacity(0.6))
                .flex()
                .flex_col()
                .items_center()
                .py_3()
                .gap_2()
                .child(
                    div().id("expand-sidebar").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = false;
                        cx.notify();
                    })).child(icon(widgets::icon_expand(), theme.ink_dim, spx(16.))),
                )
                .child(
                    div().id("new-article").size(spx(36.)).rounded(Theme::radius_sm()).bg(theme.accent).text_color(theme.accent_ink).cursor(CursorStyle::PointingHand).hover(|st| st.opacity(0.9)).on_click(cx.listener(|this, _, _, cx| this.go_home(cx))).flex().items_center().justify_center().child(icon(icon_plus(), theme.accent_ink, spx(16.))),
                )
                .child(div().id("rail-articles").flex_1().min_h(spx(0.)).overflow_y_scroll().flex().flex_col().items_center().gap_2().children(rail))
                .child(div().id("theme-toggle").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.cycle_theme(cx))).child(icon(theme_icon, theme.ink_dim, spx(16.))))
                .child(div().id("open-settings").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))).child(icon(icon_settings(), theme.ink_dim, spx(16.))))
                .into_any_element();
        }
        div()
            .w(Theme::sidebar_width())
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(theme.line)
            .bg(theme.paper2.opacity(0.6))
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().size(spx(34.)).rounded(spx(9.)).bg(theme.ink).flex().items_center().justify_center().text_size(tpx(13.)).font_weight(gpui::FontWeight::BOLD).text_color(theme.paper).child("LH"))
                    .child(div().flex_1().text_size(tpx(15.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).child("Learning Harness"))
                    .child(
                        div().id("collapse-sidebar").size(spx(28.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_faint).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_collapsed = true;
                            cx.notify();
                        })).child(icon(widgets::icon_collapse(), theme.ink_faint, spx(15.))),
                    ),
            )
            .child(div().px_3().py_2().rounded(Theme::radius_sm()).border_1().border_color(theme.line).bg(theme.card).child(self.filter.clone()))
            .child(
                div()
                    .id("new-article")
                    .px_3()
                    .py_2()
                    .rounded(Theme::radius_sm())
                    .bg(theme.accent)
                    .text_color(theme.accent_ink)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|st| st.opacity(0.9))
                    .active(|st| st.opacity(0.75))
                    .on_click(cx.listener(|this, _, _, cx| this.go_home(cx)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(icon_plus(), theme.accent_ink, spx(15.)))
                    .child(div().text_size(tpx(13.5)).font_weight(gpui::FontWeight::MEDIUM).child(tr("Новая статья"))),
            )
            .child(div().text_size(tpx(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink_faint).px_1().child(if query.is_empty() { tr("СТАТЬИ") } else { tr("РЕЗУЛЬТАТЫ") }))
            .child(div().id("articles").flex_1().overflow_y_scroll().flex().flex_col().gap(spx(2.)).children(items))
            .child(
                div().flex().items_center().gap_1().child(
                    div().id("theme-toggle").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.cycle_theme(cx))).child(icon(theme_icon, theme.ink_dim, spx(16.))),
                ).child(div().text_size(tpx(12.)).text_color(theme.ink_faint).flex_1().child(theme_tip))
                    .child(div().id("open-settings").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))).child(icon(icon_settings(), theme.ink_dim, spx(16.)))),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>, compact: bool) -> gpui::AnyElement {
        if self.mode == AppMode::Wiki {
            return self.render_wiki_sidebar(cx, compact);
        }
        let theme = cx.global::<ThemeGlobal>().0.clone();
        let query = self.filter.read(cx).text.to_lowercase();
        let rows: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| query.is_empty() || s.title.to_lowercase().contains(&query))
            .take(200)
            .cloned()
            .collect();
        let current_dir = if matches!(self.screen, Screen::Session) { self.session.as_ref().map(|v| v.read(cx).engine.dir.clone()) } else { None };
        let mut items: Vec<gpui::AnyElement> = Vec::new();
        for s in rows {
            let active = current_dir.as_ref() == Some(&s.dir);
            let phase = store::phase_label(s.phase);
            let dir = s.dir.clone();
            let ctx_dir = s.dir.clone();
            let ctx_title = s.title.clone();
            items.push(
                div()
                    .id(gpui::ElementId::Name(format!("topic-{}", s.dir.display()).into()))
                    .px_3()
                    .py(spx(9.))
                    .rounded(Theme::radius_sm())
                    .cursor(CursorStyle::PointingHand)
                    .border_l_2()
                    .border_color(if active { theme.ink } else { gpui::rgba(0x00000000) })
                    .when(active, |d| d.bg(theme.paper2))
                    .when(!active, |d| d.hover(|st| st.bg(theme.paper2)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.open_context_menu(ctx_dir.clone(), ctx_title.clone(), event.position.x, event.position.y, cx);
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_session(s.dir.clone(), cx)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(spx(2.))
                            .child(div().text_size(tpx(13.5)).line_height(tpx(18.)).text_color(theme.ink).when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD)).text_ellipsis().child(s.title.clone()))
                            .child(div().flex().items_center().gap_2().text_size(tpx(11.5)).text_color(theme.ink_faint).child(phase.to_string()).when(s.total > 0, |d| d.child(format!("· {}/{}", s.done, s.total)))),
                    )
                    .child(
                        div()
                            .id(gpui::ElementId::Name(format!("topic-delete-{}", dir.display()).into()))
                            .size(spx(24.))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .rounded(Theme::radius_sm())
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme.ink_faint)
                            .hover(|st| st.text_color(theme.bad).bg(theme.card))
                            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                            .on_click(cx.listener(move |this, _, _, cx| this.confirm_delete_session(dir.clone(), cx)))
                            .child(icon(widgets::icon_trash(), theme.ink_faint, spx(13.))),
                    )
                    .into_any_element(),
            );
        }
        let mode = self.cfg.borrow().theme;
        let (theme_icon, theme_tip) = match mode {
            crate::config::Theme::System => (icon_sun(), tr("Системная тема")),
            crate::config::Theme::Light => (icon_sun(), tr("Светлая тема")),
            crate::config::Theme::Dark => (icon_moon(), tr("Тёмная тема")),
        };
        if compact {
            // Icon rail (narrow window or collapsed by the learner): topics shrink to
            // their first letters, the most recently touched at the top.
            let mut rail_topics: Vec<gpui::AnyElement> = Vec::new();
            for (i, s) in self.sessions.iter().take(14).enumerate() {
                let session = s.clone();
                let ctx_dir = s.dir.clone();
                let ctx_title = s.title.clone();
                let letter = s.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                let active = current_dir.as_ref() == Some(&s.dir);
                rail_topics.push(
                    div()
                        .id(gpui::ElementId::Name(format!("rail-topic-{i}").into()))
                        .size(spx(30.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(tpx(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .when(active, |d| {
                            // The open session is a filled, dark circle.
                            d.bg(theme.ink).text_color(theme.paper)
                        })
                        .when(!active, |d| {
                            d.text_color(theme.ink_dim).bg(theme.paper2).hover(|st| st.bg(theme.line))
                        })
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.open_context_menu(ctx_dir.clone(), ctx_title.clone(), event.position.x, event.position.y, cx);
                            cx.stop_propagation();
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_session(session.dir.clone(), cx)))
                        .child(letter)
                        .into_any_element(),
                );
            }
            return div()
                .w(Theme::rail_width())
                .flex_shrink_0()
                .h_full()
                .border_r_1()
                .border_color(theme.line)
                .bg(theme.paper2.opacity(0.6))
                .flex()
                .flex_col()
                .items_center()
                .py_3()
                .gap_2()
                .child(
                    div().id("expand-sidebar").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = false;
                        cx.notify();
                    })).child(icon(widgets::icon_expand(), theme.ink_dim, spx(16.))),
                )
                .child(
                    div().id("new-topic").size(spx(36.)).rounded(Theme::radius_sm()).bg(theme.accent).text_color(theme.accent_ink).cursor(CursorStyle::PointingHand).hover(|st| st.opacity(0.9)).active(|st| st.opacity(0.75)).on_click(cx.listener(|this, _, _, cx| this.go_home(cx))).flex().items_center().justify_center().child(icon(icon_plus(), theme.accent_ink, spx(16.))),
                )
                .child(div().id("rail-topics").flex_1().min_h(spx(0.)).overflow_y_scroll().flex().flex_col().items_center().gap_2().children(rail_topics))
                .child(div().id("theme-toggle").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.cycle_theme(cx))).child(icon(theme_icon, theme.ink_dim, spx(16.))))
                .child(div().id("open-settings").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))).child(icon(icon_settings(), theme.ink_dim, spx(16.))))
                .into_any_element();
        }
        div()
            .w(Theme::sidebar_width())
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(theme.line)
            .bg(theme.paper2.opacity(0.6))
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().size(spx(34.)).rounded(spx(9.)).bg(theme.ink).flex().items_center().justify_center().text_size(tpx(13.)).font_weight(gpui::FontWeight::BOLD).text_color(theme.paper).child("LH"))
                    .child(div().flex_1().text_size(tpx(15.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).child("Learning Harness"))
                    .child(
                        div().id("collapse-sidebar").size(spx(28.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_faint).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_collapsed = true;
                            cx.notify();
                        })).child(icon(widgets::icon_collapse(), theme.ink_faint, spx(15.))),
                    ),
            )
            .child(div().px_3().py_2().rounded(Theme::radius_sm()).border_1().border_color(theme.line).bg(theme.card).child(self.filter.clone()))
            .child(
                div()
                    .id("new-topic")
                    .px_3()
                    .py_2()
                    .rounded(Theme::radius_sm())
                    .bg(theme.accent)
                    .text_color(theme.accent_ink)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|st| st.opacity(0.9))
                    .active(|st| st.opacity(0.75))
                    .on_click(cx.listener(|this, _, _, cx| this.go_home(cx)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(icon_plus(), theme.accent_ink, spx(15.)))
                    .child(div().text_size(tpx(13.5)).font_weight(gpui::FontWeight::MEDIUM).child(tr("Новая тема"))),
            )
            .child(div().text_size(tpx(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink_faint).px_1().child(if query.is_empty() { tr("ТЕМЫ") } else { tr("РЕЗУЛЬТАТЫ") }))
            .child(div().id("topics").flex_1().overflow_y_scroll().flex().flex_col().gap(spx(2.)).children(items))
            .child(
                div().flex().items_center().gap_1().child(
                    div().id("theme-toggle").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.cycle_theme(cx))).child(icon(theme_icon, theme.ink_dim, spx(16.))),
                ).child(div().text_size(tpx(12.)).text_color(theme.ink_faint).flex_1().child(theme_tip))
                    .child(div().id("open-settings").size(spx(32.)).rounded(Theme::radius_sm()).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)).on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))).child(icon(icon_settings(), theme.ink_dim, spx(16.)))),
            )
            .into_any_element()
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Resolve the theme (system appearance or explicit preference).
        let pref = self.cfg.borrow().theme;
        let dark = match pref {
            crate::config::Theme::System => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
            crate::config::Theme::Light => false,
            crate::config::Theme::Dark => true,
        };
        let theme = Theme::for_dark(dark);
        if cx.global::<ThemeGlobal>().0.dark != dark {
            cx.set_global(ThemeGlobal(theme.clone()));
        }
        let main = match self.screen {
            Screen::Home => self.home.clone().into_any_element(),
            Screen::Session => self.session.clone().map(|v| v.into_any_element()).unwrap_or_else(|| div().into_any_element()),
            Screen::Wiki => self.wiki.clone().map(|v| v.into_any_element()).unwrap_or_else(|| div().into_any_element()),
        };
        let toast = self.toast.as_ref().map(|t| (t.text.clone(), t.id, t.error));
        let compact = self.sidebar_collapsed || window.viewport_size().width < Theme::compact_width();
        div()
            .size_full()
            .bg(theme.paper)
            .text_color(theme.ink)
            .font_family(theme::FONT)
            .text_size(tpx(14.))
            .flex()
            .child(self.render_sidebar(cx, compact))
            .child(div().flex_1().min_w(spx(0.)).h_full().flex().flex_col().child(main))
            .children(toast.map(|(text, id, error)| {
                let bg = if error { theme.bad } else { theme.ink };
                let fg = if error { gpui::rgb(0xffffff) } else { theme.paper };
                div().absolute().bottom(spx(20.)).left(if compact { Theme::rail_width() } else { Theme::sidebar_width() }).right_0().px_4().flex().justify_center().child(
                    div()
                        .id(gpui::ElementId::Name(format!("toast-{id}").into()))
                        .max_w(spx(560.))
                        .min_w_0()
                        .px_4()
                        .py_2()
                        .rounded(Theme::radius_sm())
                        .bg(bg)
                        .text_color(fg)
                        .text_size(tpx(13.))
                        .line_height(tpx(18.))
                        .shadow_md()
                        .cursor(CursorStyle::PointingHand)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toast = None;
                            cx.notify();
                        }))
                        .child(text)
                        .with_animation(
                            gpui::ElementId::Name(format!("toast-anim-{id}").into()),
                            gpui::Animation::new(Duration::from_millis(4_500)).with_easing(gpui::linear),
                            move |el, t| {
                                // Slide up quickly, hold, then fade out and settle slightly.
                                let appear = (t / 0.07).clamp(0., 1.);
                                let appear_eased = 1. - (1. - appear).powi(3);
                                let fade = if t > 0.90 { 1. - ((t - 0.90) / 0.10).clamp(0., 1.) } else { 1. };
                                let rise = (1. - appear_eased) * spx(18.);
                                let sink = if t > 0.90 { ((t - 0.90) / 0.10).clamp(0., 1.) * spx(6.) } else { spx(0.) };
                                el.opacity(appear.min(fade)).mb(rise - sink)
                            },
                        ),
                )
            }))
            // Settings modal: the screen underneath stays visible.
            .children(self.settings.clone().map(|view| {
                div()
                    .id("settings-overlay")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .bg(theme.ink.opacity(0.32))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.close_settings(cx);
                    }))
                    .child(
                        div()
                            .id("settings-card")
                            .w_full()
                            .max_w(spx(980.))
                            .h_full()
                            .max_h(spx(660.))
                            .rounded(Theme::radius())
                            .bg(theme.paper)
                            .border_1()
                            .border_color(theme.line2)
                            .shadow_xl()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| {
                                // Clicks inside the card must not reach the scrim.
                                cx.stop_propagation();
                            }))
                            .child(view),
                    )
            }))
            .children(self.context_menu.as_ref().map(|_| {
                div()
                    .id("context-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
            }))
            .children(self.context_menu.as_ref().map(|menu| {
                let menu = menu.clone();
                let dir_practice = menu.dir.clone();
                let dir_exam = menu.dir.clone();
                let dir_delete = menu.dir.clone();
                div()
                    .id("context-menu")
                    .absolute()
                    .left(menu.x)
                    .top(menu.y)
                    .w(spx(220.))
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
                    .child(div().px_3().py_2().text_size(tpx(12.)).text_color(theme.ink_faint).text_ellipsis().child(menu.title.clone()))
                    .child(
                        div()
                            .id("ctx-practice")
                            .px_3()
                            .py_2()
                            .rounded(spx(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(13.))
                            .text_color(theme.ink)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(move |this, _, _, cx| this.start_session_action(dir_practice.clone(), SessionAction::Practice, cx)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(icon_practice(), theme.ink_dim, spx(15.)))
                            .child(tr("Начать практику")),
                    )
                    .child(
                        div()
                            .id("ctx-exam")
                            .px_3()
                            .py_2()
                            .rounded(spx(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(13.))
                            .text_color(theme.ink)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(move |this, _, _, cx| this.start_session_action(dir_exam.clone(), SessionAction::Exam, cx)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(icon_exam(), theme.ink_dim, spx(15.)))
                            .child(tr("Начать экзамен")),
                    )
                    .child(div().my(spx(2.)).h(spx(1.)).bg(theme.line))
                    .child(
                        div()
                            .id("ctx-delete")
                            .px_3()
                            .py_2()
                            .rounded(spx(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(13.))
                            .text_color(theme.bad)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.confirm_delete_session(dir_delete.clone(), cx);
                            }))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(icon_trash(), theme.bad, spx(15.)))
                            .child(tr("Удалить")),
                    )
            }))
            .children(self.article_menu.as_ref().map(|_| {
                div()
                    .id("article-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.article_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                        this.article_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
            }))
            .children(self.article_menu.as_ref().map(|menu| {
                let menu = menu.clone();
                let slug = menu.slug.clone();
                let title = menu.title.clone();
                div()
                    .id("article-menu")
                    .absolute()
                    .left(menu.x)
                    .top(menu.y)
                    .w(spx(220.))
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
                    .child(div().px_3().py_2().text_size(tpx(12.)).text_color(theme.ink_faint).text_ellipsis().child(menu.title.clone()))
                    .child(
                        div()
                            .id("article-ctx-delete")
                            .px_3()
                            .py_2()
                            .rounded(spx(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(tpx(13.))
                            .text_color(theme.bad)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.article_menu = None;
                                this.confirm_delete_article(slug.clone(), title.clone(), cx);
                            }))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(icon_trash(), theme.bad, spx(15.)))
                            .child(tr("Удалить")),
                    )
            }))
            .children(self.delete_confirm.as_ref().map(|target| {
                let (heading, title) = match target {
                    DeleteTarget::Session { title, .. } => (tr("Удалить сессию?"), title.clone()),
                    DeleteTarget::Article { title, .. } => (tr("Удалить статью?"), title.clone()),
                };
                div()
                    .id("delete-overlay")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .bg(theme.ink.opacity(0.32))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.cancel_delete(cx)))
                    .child(
                        div()
                            .id("delete-card")
                            .w_full()
                            .max_w(spx(460.))
                            .p_5()
                            .rounded(Theme::radius())
                            .bg(theme.paper)
                            .border_1()
                            .border_color(theme.line2)
                            .shadow_xl()
                            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_3()
                                    .child(
                                        div()
                                            .size(spx(36.))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(theme.bad.opacity(0.12))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon(icon_trash(), theme.bad, spx(17.))),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(div().text_size(tpx(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).child(heading))
                                            .child(div().text_size(tpx(13.5)).line_height(tpx(20.)).text_color(theme.ink_dim).child(trf("«{}» и её файлы будут удалены безвозвратно.", &[&title]))),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        button("delete-cancel", &theme, ButtonKind::Outline)
                                            .on_click(cx.listener(|this, _, _, cx| this.cancel_delete(cx)))
                                            .child(tr("Отмена")),
                                    )
                                    .child(
                                        div()
                                            .id("delete-confirm")
                                            .px_4()
                                            .py_2()
                                            .rounded(Theme::radius_sm())
                                            .bg(theme.bad)
                                            .text_color(gpui::rgb(0xffffff))
                                            .text_size(tpx(14.))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|st| st.opacity(0.9))
                                            .active(|st| st.opacity(0.78))
                                            .on_click(cx.listener(|this, _, _, cx| this.confirm_delete(cx)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(tr("Удалить")),
                                    ),
                            ),
                    )
            }))
            .relative()
    }
}

/// Open the main window.
pub fn open_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(spx(1280.), spx(820.)), cx);
    let task = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(spx(480.), spx(420.))),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Learning Harness".into()), ..Default::default() }),
            ..Default::default()
        },
        |_, cx| cx.new(|cx| AppView::new(cx)),
    );
    cx.spawn(async move |_| {
        if let Err(e) = task.await {
            log::error!("cannot open window: {e:?}");
        }
    })
    .detach();
}
