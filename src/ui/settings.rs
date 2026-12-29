//! Settings: appearance, providers (OpenAI-compatible endpoints with key and proxy), models,
//! tutor parameters, dictation, connection test.

use gpui::{div, App, AppContext, Context, CursorStyle, EventEmitter, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder};
use crate::lang::{tr, trf};
use std::cell::RefCell;
use std::rc::Rc;

use super::theme::Theme;
use super::widgets::{button, icon, icon_check, icon_plus, icon_trash, icon_x, ButtonKind, Slider, TextField};
use crate::config::{Config, DictationMode, ModelRef, Provider, Role, Theme as ThemePref};
use super::scale::{spx, tpx};

pub enum SettingsEvent {
    Back,
}

struct ProviderFields {
    name: gpui::Entity<TextField>,
    base_url: gpui::Entity<TextField>,
    api_key: gpui::Entity<TextField>,
    proxy: gpui::Entity<TextField>,
    add_model: gpui::Entity<TextField>,
}

pub struct SettingsView {
    cfg: Rc<RefCell<Config>>,
    providers: Vec<ProviderFields>,
    exam_min: gpui::Entity<TextField>,
    exam_max: gpui::Entity<TextField>,
    ladder_min: gpui::Entity<TextField>,
    ladder_max: gpui::Entity<TextField>,
    status: Option<(bool, String)>,
    testing: bool,
    /// Narrow window: two-column rows wrap into one column.
    narrow: bool,
    ui_scale: gpui::Entity<Slider>,
    font_scale: gpui::Entity<Slider>,
    /// The settings section shown on the right of the modal.
    section: Section,
}

/// Sections of the settings modal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    Appearance,
    Providers,
    Models,
    Tutor,
    Dictation,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

fn current_theme(cx: &App) -> Theme {
    cx.global::<super::ThemeGlobal>().0.clone()
}

/// One choice in a segmented control.
fn chip(id: String, label: &str, active: bool, theme: &Theme, on_click: impl Fn(&mut Window, &mut App) + 'static) -> gpui::AnyElement {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .px_3()
        .py(spx(7.))
        .rounded(Theme::radius_sm())
        .border_1()
        .border_color(if active { theme.ink } else { theme.line2 })
        .bg(if active { theme.accent } else { theme.card })
        .text_color(if active { theme.accent_ink } else { theme.ink_dim })
        .text_size(tpx(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor(CursorStyle::PointingHand)
        .when(active, |d| d.hover(|st| st.opacity(0.88)).active(|st| st.opacity(0.7)))
        .when(!active, |d| d.hover(|st| st.bg(theme.paper2)).active(|st| st.bg(theme.line)))
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| on_click(window, cx))
        .child(label.to_string())
        .into_any_element()
}

fn save(cfg: &Rc<RefCell<Config>>) {
    if let Err(e) = cfg.borrow().save() {
        log::error!("cannot save config: {e}");
    }
}

/// Mutate the config, then save it. The mutable borrow is released before saving, so the
/// saver may borrow again (a borrow held across `save` would panic).
fn edit(cfg: &Rc<RefCell<Config>>, change: impl FnOnce(&mut Config)) {
    {
        let mut c = cfg.borrow_mut();
        change(&mut c);
    }
    save(cfg);
}

impl SettingsView {
    pub fn new(cfg: Rc<RefCell<Config>>, cx: &mut Context<Self>) -> Self {
        let number = |cx: &mut Context<Self>, value: u8| {
            cx.new(|cx| {
                let mut f = TextField::new(cx, "");
                f.text = value.to_string();
                f
            })
        };
        let (exam_min, exam_max, ladder_min, ladder_max) = (number(cx, cfg.borrow().tutor.exam_min_questions), number(cx, cfg.borrow().tutor.exam_max_questions), number(cx, cfg.borrow().tutor.ladder_min_levels), number(cx, cfg.borrow().tutor.ladder_max_levels));
        let cfg_for_fields = cfg.clone();
        let weak = cx.weak_entity();
        let ui_scale_view = cx.new(|cx| {
            let mut sl = Slider::new(cx);
            sl.stops = (70..=160).map(|v| v as u8).collect::<Vec<_>>();
            sl.value = (cfg.borrow().ui.scale * 100.0).round() as u8;
            let cfg = cfg.clone();
            // While dragging only the label moves; the factors apply on release.
            let weak = weak.clone();
            sl.on_change = Some(Box::new(move |_v, _window, cx| {
                let _ = weak.update(cx, |_, cx| cx.notify());
            }));
            sl.on_commit = Some(Box::new(move |v, window, _cx| {
                // Apply only when the value really changed, so a stray press on the
                // knob does not re-run the scale and jolt the whole window.
                if (cfg.borrow().ui.scale * 100.0).round() as i32 != v as i32 {
                    edit(&cfg, |c| c.ui.scale = v as f32 / 100.0);
                    // The factors are global atomics: update them BEFORE the refresh
                    // so every view (including the modal card) redraws at the new
                    // scale in one consistent frame.
                    {
                        let cfg = cfg.borrow();
                        super::scale::set_scale(cfg.ui.scale, cfg.ui.font_scale);
                    }
                    window.refresh();
                }
            }));
            sl
        });
        let font_scale_view = cx.new(|cx| {
            let mut sl = Slider::new(cx);
            sl.stops = (70..=160).map(|v| v as u8).collect::<Vec<_>>();
            sl.value = (cfg.borrow().ui.font_scale * 100.0).round() as u8;
            let cfg = cfg.clone();
            let weak = weak.clone();
            sl.on_change = Some(Box::new(move |_v, _window, cx| {
                let _ = weak.update(cx, |_, cx| cx.notify());
            }));
            sl.on_commit = Some(Box::new(move |v, window, _cx| {
                if (cfg.borrow().ui.font_scale * 100.0).round() as i32 != v as i32 {
                    edit(&cfg, |c| c.ui.font_scale = v as f32 / 100.0);
                    {
                        let cfg = cfg.borrow();
                        super::scale::set_scale(cfg.ui.scale, cfg.ui.font_scale);
                    }
                    window.refresh();
                }
            }));
            sl
        });
        let mut view = Self { cfg, providers: Vec::new(), exam_min, exam_max, ladder_min, ladder_max, status: None, testing: false, narrow: false,
            ui_scale: ui_scale_view, font_scale: font_scale_view,
            section: Section::Appearance };
        // Each number field writes its own value; fields must not read each other during updates.
        let mut wire = |field: &gpui::Entity<TextField>, setter: fn(&mut crate::config::TutorSettings, u8)| {
            let cfg = cfg_for_fields.clone();
            field.update(cx, |f, _| {
                f.on_change = Some(Box::new(move |text, _window, _cx| {
                    if let Ok(v) = text.trim().parse::<u8>() {
                        edit(&cfg, |c| {
                            setter(&mut c.tutor, v);
                            if c.tutor.exam_max_questions < c.tutor.exam_min_questions {
                                c.tutor.exam_max_questions = c.tutor.exam_min_questions;
                            }
                            if c.tutor.ladder_max_levels < c.tutor.ladder_min_levels {
                                c.tutor.ladder_max_levels = c.tutor.ladder_min_levels;
                            }
                        });
                    }
                }));
            });
        };
        wire(&view.exam_min, |t, v| t.exam_min_questions = v.clamp(1, 50));
        wire(&view.exam_max, |t, v| t.exam_max_questions = v.clamp(1, 100));
        wire(&view.ladder_min, |t, v| t.ladder_min_levels = v.clamp(2, 10));
        wire(&view.ladder_max, |t, v| t.ladder_max_levels = v.clamp(2, 12));
        view.rebuild_providers(cx);
        view
    }

    fn rebuild_providers(&mut self, cx: &mut Context<Self>) {
        self.providers.clear();
        for index in 0..self.cfg.borrow().providers.len() {
            self.providers.push(ProviderFields {
                name: self.field(cx, index, Field::Name),
                base_url: self.field(cx, index, Field::BaseUrl),
                api_key: self.field(cx, index, Field::ApiKey),
                proxy: self.field(cx, index, Field::Proxy),
                add_model: cx.new(|cx| {
                    let mut f = TextField::new(cx, "id модели и Enter, например gpt-4o-mini");
                    let cfg = self.cfg.clone();
                    let field = cx.weak_entity();
                    f.on_submit = Some(Box::new(move |text, _window, cx| {
                        let id = text.trim().to_string();
                        if id.is_empty() {
                            return;
                        }
                        edit(&cfg, |c| {
                            let Some(p) = c.providers.get_mut(index) else { return };
                            if p.models.iter().any(|m| m.id == id) {
                                return;
                            }
                            let provider_name = p.name.clone();
                            p.models.push(crate::config::ModelDef { id: id.clone(), label: String::new() });
                            // With a single model overall it is the obvious default.
                            if c.providers.iter().map(|p| p.models.len()).sum::<usize>() == 1 && c.models.default.is_none() {
                                c.models.default = Some(ModelRef { provider: provider_name, model: id.clone() });
                            }
                        });
                        // The field is being updated while its own submit runs; clear it after.
                        let field = field.clone();
                        cx.spawn(async move |cx| {
                            let _ = field.update(cx, |f, cx| f.clear(cx));
                        })
                        .detach();
                    }));
                    f
                }),
            });
        }
        cx.notify();
    }

    fn field(&self, cx: &mut Context<Self>, index: usize, field: Field) -> gpui::Entity<TextField> {
        let cfg = self.cfg.clone();
        let (placeholder, masked, initial) = {
            let providers = &cfg.borrow().providers;
            let p = &providers[index];
            match field {
                Field::Name => ("Название", false, p.name.clone()),
                Field::BaseUrl => ("https://api.openai.com/v1", false, p.base_url.clone()),
                Field::ApiKey => ("sk-…", true, p.api_key.clone()),
                Field::Proxy => ("socks5://127.0.0.1:1080 (необязательно)", false, p.proxy.clone()),
            }
        };
        cx.new(move |cx| {
            let mut f = TextField::new(cx, placeholder);
            f.masked = masked;
            f.text = initial;
            f.on_change = Some(Box::new(move |text, _window, _cx| {
                edit(&cfg, |c| {
                    let p = c.providers.get_mut(index).unwrap();
                    match field {
                        Field::Name => p.name = text.to_string(),
                        Field::BaseUrl => p.base_url = text.trim().to_string(),
                        Field::ApiKey => p.api_key = text.trim().to_string(),
                        Field::Proxy => p.proxy = text.trim().to_string(),
                    }
                });
            }));
            f
        })
    }

    fn add_provider(&mut self, cx: &mut Context<Self>) {
        let name = self.cfg.borrow().unique_provider_name("Provider");
        self.cfg.borrow_mut().providers.push(Provider { name, base_url: String::new(), api_key: String::new(), proxy: String::new(), models: Vec::new() });
        save(&self.cfg);
        self.rebuild_providers(cx);
    }

    fn remove_provider(&mut self, index: usize, cx: &mut Context<Self>) {
        let removed = {
            let mut cfg = self.cfg.borrow_mut();
            if cfg.providers.len() <= index {
                return;
            }
            let removed = cfg.providers.remove(index);
            let name = removed.name.clone();
            if cfg.models.default.as_ref().is_some_and(|m| m.provider == name) {
                cfg.models.default = None;
            }
            if cfg.models.tutor.as_ref().is_some_and(|m| m.provider == name) {
                cfg.models.tutor = None;
            }
            if cfg.models.exam.as_ref().is_some_and(|m| m.provider == name) {
                cfg.models.exam = None;
            }
            removed
        };
        save(&self.cfg);
        let _ = removed;
        self.rebuild_providers(cx);
    }

    fn remove_model(&mut self, provider: usize, model: usize, cx: &mut Context<Self>) {
        {
            let mut cfg = self.cfg.borrow_mut();
            if let Some(p) = cfg.providers.get_mut(provider) {
                let removed = p.models.remove(model);
                let reference = ModelRef { provider: p.name.clone(), model: removed.id };
                if cfg.models.default.as_ref() == Some(&reference) {
                    cfg.models.default = None;
                }
                if cfg.models.tutor.as_ref() == Some(&reference) {
                    cfg.models.tutor = None;
                }
                if cfg.models.exam.as_ref() == Some(&reference) {
                    cfg.models.exam = None;
                }
            }
        };
        save(&self.cfg);
        self.rebuild_providers(cx);
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        if self.testing {
            return;
        }
        let (provider, model) = match self.cfg.borrow().model_for(Role::Tutor) {
            Some(pair) => (pair.0.clone(), pair.1.id.clone()),
            None => {
                self.status = Some((false, tr("Выберите основную модель.")));
                cx.notify();
                return;
            }
        };
        let client = match crate::llm::LlmClient::new(&provider, &model) {
            Ok(c) => c,
            Err(e) => {
                self.status = Some((false, e.to_string()));
                cx.notify();
                return;
            }
        };
        self.testing = true;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let handle = super::tokio_runtime().spawn(async move {
                let messages = vec![crate::store::ApiMessage::user("Reply with the single word OK.")];
                client.chat(&messages, &[]).await.map(|r| r.text).map_err(|e| e.to_string())
            });
            let result = handle.await.unwrap_or_else(|e| Err(e.to_string()));
            this.update(cx, |v, cx| {
                v.testing = false;
                v.status = Some(match result {
                    Ok(text) => (true, trf("Соединение работает. Ответ модели: {}", &[&text.trim().chars().take(80).collect::<String>()])),
                    Err(e) => (false, e),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_provider(&self, index: usize, fields: &ProviderFields, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = current_theme(cx);
        let provider = self.cfg.borrow().providers[index].clone();
        let models: Vec<gpui::AnyElement> = provider
            .models
            .iter()
            .enumerate()
            .map(|(mi, m)| {
                let theme = theme.clone();
                div()
                    .id(gpui::ElementId::Name(format!("model-{index}-{mi}").into()))
                    .pl_3()
                    .pr_1()
                    .py(spx(4.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.line2)
                    .bg(theme.paper2)
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor(CursorStyle::PointingHand)
                    .hover(|st| st.border_color(theme.bad))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_model(index, mi, cx)))
                    .child(div().text_size(tpx(13.)).text_color(theme.ink).child(m.display().to_string()))
                    .child(icon(icon_x(), theme.ink_faint, spx(12.)))
                    .into_any_element()
            })
            .collect();
        let field = |label: &str, entity: &gpui::Entity<TextField>, cx: &mut Context<Self>| -> gpui::AnyElement {
            let theme = current_theme(cx);
            div()
                .flex_1()
                .min_w(spx(220.))
                .flex()
                .flex_col()
                .gap(spx(4.))
                .child(div().text_size(tpx(12.)).text_color(theme.ink_dim).child(label.to_string()))
                .child(div().px_3().py_2().rounded(Theme::radius_sm()).border_1().border_color(theme.line2).bg(theme.card).child(entity.clone()))
                .into_any_element()
        };
        div()
            .p_4()
            .rounded(Theme::radius())
            .border_1()
            .border_color(theme.line)
            .bg(theme.card)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().flex().items_center().gap_3().child(div().flex_1().text_size(tpx(14.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.ink).child(if provider.name.is_empty() { trf("Провайдер {}", &[&(index + 1)]) } else { provider.name.clone() }))
                    .child(
                        div().id(gpui::ElementId::Name(format!("remove-provider-{index}").into())).cursor(CursorStyle::PointingHand).p_1().rounded(Theme::radius_sm()).hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_provider(index, cx)))
                            .child(icon(icon_trash(), theme.ink_faint, spx(15.))),
                    ),
            )
            .child(div().flex().flex_wrap().gap_3().child(field(&tr("Название"), &fields.name, cx)).child(field(&tr("Base URL (OpenAI-совместимый)"), &fields.base_url, cx)))
            .child(div().flex().flex_wrap().gap_3().child(field(&tr("API-ключ"), &fields.api_key, cx)).child(field(&tr("Прокси для этого провайдера"), &fields.proxy, cx)))
            .child(div().text_size(tpx(12.)).text_color(theme.ink_dim).child(tr("Модели")))
            .child(div().flex().flex_wrap().gap_2().children(models))
            .child(div().px_3().py_1().rounded(Theme::radius_sm()).border_1().border_color(theme.line).bg(theme.paper).child(fields.add_model.clone()))
            .into_any_element()
    }

    fn render_models(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = current_theme(cx);
        let cfg = self.cfg.borrow();
        let mut options: Vec<(ModelRef, String)> = Vec::new();
        for p in &cfg.providers {
            for m in &p.models {
                options.push((ModelRef { provider: p.name.clone(), model: m.id.clone() }, format!("{} · {}", p.name, m.display())));
            }
        }
        drop(cfg);
        let option_chips = |this: &Self, current: &Option<ModelRef>, role: Option<Role>, cx: &mut Context<Self>| -> Vec<gpui::AnyElement> {
            let theme = current_theme(cx);
            let mut out = vec![chip(
                format!("role-{:?}-default", role).replace('"', ""),
                (if role.is_none() { tr("Не выбрана") } else { tr("Как основная") }).as_str(),
                current.is_none(),
                &theme,
                {
                    let cfg = this.cfg.clone();
                    move |_window, _cx| {
                        edit(&cfg, |c| {
                            match role {
                                Some(Role::Tutor) => c.models.tutor = None,
                                Some(Role::Exam) => c.models.exam = None,
                                None => c.models.default = None,
                            }
                        });
                    }
                },
            )];
            for (i, (reference, label)) in options.iter().enumerate() {
                let active = current.as_ref() == Some(reference);
                out.push(chip(
                    format!("role-{:?}-{i}", role).replace('"', ""),
                    label,
                    active,
                    &theme,
                    {
                        let cfg = this.cfg.clone();
                        let reference = reference.clone();
                        move |_window, _cx| {
                            edit(&cfg, |c| {
                                match role {
                                    Some(Role::Tutor) => c.models.tutor = Some(reference.clone()),
                                    Some(Role::Exam) => c.models.exam = Some(reference.clone()),
                                    None => c.models.default = Some(reference.clone()),
                                }
                            });
                        }
                    },
                ));
            }
            out
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_size(tpx(13.)).text_color(theme.ink).child(tr("Основная модель")))
            .child(div().flex().flex_wrap().gap_2().children(option_chips(self, &self.cfg.borrow().models.default, None, cx)))
            .child(div().text_size(tpx(13.)).text_color(theme.ink).child(tr("Для проверки знаний, плана и обучения")))
            .child(div().flex().flex_wrap().gap_2().children(option_chips(self, &self.cfg.borrow().models.tutor, Some(Role::Tutor), cx)))
            .child(div().text_size(tpx(13.)).text_color(theme.ink).child(tr("Для экзамена")))
            .child(div().flex().flex_wrap().gap_2().children(option_chips(self, &self.cfg.borrow().models.exam, Some(Role::Exam), cx)))
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Field {
    Name,
    BaseUrl,
    ApiKey,
    Proxy,
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = current_theme(cx);
        self.narrow = window.viewport_size().width < Theme::compact_width();
        {
            let cfg = self.cfg.borrow();
            super::scale::set_scale(cfg.ui.scale, cfg.ui.font_scale);
            crate::lang::set_lang(&cfg.language);
        }
        let (pref, language, dictation) = {
            let cfg = self.cfg.borrow();
            (cfg.theme, cfg.language.clone(), cfg.dictation.clone())
        };
        let dictation_status = cx.global::<super::DictationStatusGlobal>().0.text();

        // Left navigation of the modal; each item switches the shown section.
        let mut nav: Vec<gpui::AnyElement> = Vec::new();
        for (label, section) in [
            ("Оформление", Section::Appearance),
            ("Провайдеры", Section::Providers),
            ("Модели", Section::Models),
            ("Обучение", Section::Tutor),
            ("Диктовка", Section::Dictation),
        ] {
            let active = section == self.section;
            nav.push(
                div()
                    .id(gpui::ElementId::Name(format!("nav-{:?}", section).into()))
                    .px_3()
                    .py_2()
                    .rounded(Theme::radius_sm())
                    .text_size(tpx(13.5))
                    .cursor(CursorStyle::PointingHand)
                    .when(active, |d| {
                        d.bg(theme.paper2).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.ink)
                    })
                    .when(!active, |d| {
                        d.text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = section;
                        cx.notify();
                    }))
                    .child(tr(label))
                    .into_any_element(),
            );
        }

        // Right content per section.
        let content: Vec<gpui::AnyElement> = match self.section {
            Section::Appearance => vec![
                div().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Оформление")).into_any_element(),
                div().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Тема")).into_any_element(),
                div().flex().flex_wrap().gap_2().children(vec![
                    chip("theme-system".into(), &tr("Системная"), pref == ThemePref::System, &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().theme = ThemePref::System; save(&cfg); } }),
                    chip("theme-light".into(), &tr("Светлая"), pref == ThemePref::Light, &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().theme = ThemePref::Light; save(&cfg); } }),
                    chip("theme-dark".into(), &tr("Тёмная"), pref == ThemePref::Dark, &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().theme = ThemePref::Dark; save(&cfg); } }),
                ]).into_any_element(),
                div().mt_2().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Язык интерфейса")).into_any_element(),
                div().flex().flex_wrap().gap_2().children(vec![
                    chip("lang-ru".into(), &tr("Русский"), language == "ru", &theme, { let cfg = self.cfg.clone(); move |window, _| { cfg.borrow_mut().language = "ru".into(); save(&cfg); crate::lang::set_lang("ru"); window.refresh(); } }),
                    chip("lang-en".into(), "English", language == "en", &theme, { let cfg = self.cfg.clone(); move |window, _| { cfg.borrow_mut().language = "en".into(); save(&cfg); crate::lang::set_lang("en"); window.refresh(); } }),
                ]).into_any_element(),
                div()
                    .mt_4()
                    .flex()
                    .flex_col()
                    .gap(spx(2.))
                    .child(div().flex().items_center().gap_2().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Размер интерфейса")).child(div().flex_1()).child(div().text_size(tpx(12.)).text_color(theme.ink_faint).child(format!("{}%", self.ui_scale.read(cx).value))))
                    .child(self.ui_scale.clone())
                    .into_any_element(),
                div()
                    .mt_2()
                    .flex()
                    .flex_col()
                    .gap(spx(2.))
                    .child(div().flex().items_center().gap_2().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Размер шрифта")).child(div().flex_1()).child(div().text_size(tpx(12.)).text_color(theme.ink_faint).child(format!("{}%", self.font_scale.read(cx).value))))
                    .child(self.font_scale.clone())
                    .into_any_element(),
                div().mt_2().text_size(tpx(12.)).text_color(theme.ink_faint).child(tr("Масштаб применяется, когда вы отпускаете ползунок.")).into_any_element(),
            ],
            Section::Providers => {
                let mut out: Vec<gpui::AnyElement> = vec![
                    div().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Провайдеры")).into_any_element(),
                    div().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Любой OpenAI-совместимый API: базовый URL, ключ и, при необходимости, прокси — у каждого провайдера свой.")).into_any_element(),
                ];
                for (i, f) in self.providers.iter().enumerate() {
                    out.push(self.render_provider(i, f, cx));
                }
                out.push(div().mt_2().child(button("add-provider", &theme, ButtonKind::Outline).on_click(cx.listener(|this, _, _, cx| this.add_provider(cx))).child(icon(icon_plus(), theme.ink, spx(15.))).child(tr("Добавить провайдера"))).into_any_element());
                out
            }
            Section::Models => vec![
                div().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Модели")).into_any_element(),
                div().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Основная модель используется везде; для репетитора и экзамена можно назначить свои.")).into_any_element(),
                self.render_models(cx),
                div().mt_3().flex().items_center().gap_3().child(button("test-connection", &theme, ButtonKind::Outline).on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))).child(if self.testing { tr("Проверяю…") } else { tr("Проверить соединение") }))
                    .when(self.status.is_some(), |d| {
                        let (ok, text) = self.status.clone().unwrap();
                        d.child(div().flex().items_center().gap_2().text_size(tpx(13.)).text_color(if ok { theme.ok } else { theme.bad }).child(icon(if ok { icon_check() } else { icon_x() }, if ok { theme.ok } else { theme.bad }, spx(14.))).child(text))
                    })
                    .into_any_element(),
            ],
            Section::Tutor => vec![
                div().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Обучение")).into_any_element(),
                div().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Параметры проверок: сколько вопросов задаёт экзамен и из скольких уровней состоят лестницы проверки знаний.")).into_any_element(),
                div().flex().flex_wrap().gap_3()
                    .child(self.number_field(&tr("Вопросов на экзамене: от"), &self.exam_min, cx))
                    .child(self.number_field(&tr("до"), &self.exam_max, cx))
                    .child(self.number_field(&tr("Уровней в лестнице: от"), &self.ladder_min, cx))
                    .child(self.number_field(&tr("до"), &self.ladder_max, cx))
                    .into_any_element(),
                div().mt_2().text_size(tpx(12.)).text_color(theme.ink_faint).child(tr("Модель сама выбирает число вопросов экзамена в этом диапазоне.")).into_any_element(),
            ],
            Section::Dictation => vec![
                div().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Диктовка")).into_any_element(),
                div().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Распознавание выполняется на устройстве (tinyasr).")).into_any_element(),
                div().flex().flex_wrap().gap_2().children(vec![
                    chip("dict-hold".into(), &tr("Удерживать кнопку"), dictation.mode == DictationMode::Hold, &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().dictation.mode = DictationMode::Hold; save(&cfg); } }),
                    chip("dict-toggle".into(), &tr("Нажать — начать, ещё раз — остановить"), dictation.mode == DictationMode::Toggle, &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().dictation.mode = DictationMode::Toggle; save(&cfg); } }),
                ]).into_any_element(),
                div().mt_2().flex().gap_2().children(vec![
                    chip("dict-autostop".into(), &tr("Останавливать после паузы"), dictation.auto_stop, &theme, { let cfg = self.cfg.clone(); move |_, _| { edit(&cfg, |c| c.dictation.auto_stop = !c.dictation.auto_stop); } }),
                ]).into_any_element(),
                div().mt_2().text_size(tpx(13.)).text_color(theme.ink_dim).child(tr("Язык диктовки")).into_any_element(),
                div().flex().flex_wrap().gap_2().children(vec![
                    chip("dict-ru".into(), &tr("Русский"), dictation.language == "ru", &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().dictation.language = "ru".into(); save(&cfg); } }),
                    chip("dict-en".into(), "English", dictation.language == "en", &theme, { let cfg = self.cfg.clone(); move |_, _| { cfg.borrow_mut().dictation.language = "en".into(); save(&cfg); } }),
                ]).into_any_element(),
                div().mt_3().flex().items_center().gap_2().text_size(tpx(13.)).text_color(theme.ink_dim).child(icon(icon_check(), if cx.global::<super::DictationStatusGlobal>().0.is_ready() { theme.ok } else { theme.ink_faint }, spx(14.))).child(dictation_status).into_any_element(),
            ],
        };

        div()
            .size_full()
            .text_color(theme.ink)
            .font_family(super::theme::FONT)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.line)
                    .child(div().text_size(tpx(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Настройки")))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("settings-close")
                            .size(spx(30.))
                            .rounded(Theme::radius_sm())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme.ink_dim)
                            .hover(|st| st.bg(theme.paper2))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Back)))
                            .child(icon(icon_x(), theme.ink_dim, spx(15.))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(spx(0.))
                    .flex()
                    .child(
                        div()
                            .w(if self.narrow { spx(140.) } else { spx(190.) })
                            .flex_shrink_0()
                            .rounded_bl(Theme::radius())
                            .border_r_1()
                            .border_color(theme.line)
                            .bg(theme.paper2.opacity(0.5))
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(nav),
                    )
                    .child(
                        div()
                            .id("settings-section")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(spx(640.))
                                    .px_6()
                                    .py_5()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .children(content),
                            ),
                    ),
            )
    }
}

impl SettingsView {
    fn number_field(&self, label: &str, field: &gpui::Entity<TextField>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = current_theme(cx);
        div().flex().items_center().gap_2().child(div().text_size(tpx(13.)).text_color(theme.ink_dim).child(label.to_string())).child(div().w(spx(56.)).px_2().py_1().rounded(Theme::radius_sm()).border_1().border_color(theme.line2).bg(theme.card).child(field.clone())).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, Entity, Focusable, TestAppContext, Window};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Harness {
        view: Entity<SettingsView>,
    }

    impl gpui::Render for Harness {
        fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            let theme = Theme::light();
            cx.set_global(super::super::ThemeGlobal(theme));
            gpui::div().size_full().child(self.view.clone())
        }
    }

    fn temp_home() -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("lh-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".learningharness")).unwrap();
        std::env::set_var("HOME", &home);
        guard
    }

    #[gpui::test]
    fn provider_fields_save_and_model_enter_adds_clears_and_defaults(cx: &mut TestAppContext) {
        let _guard = temp_home();
        let cfg = Rc::new(RefCell::new(Config::default()));
        cfg.borrow_mut().providers.push(Provider {
            name: "P".into(),
            base_url: String::new(),
            api_key: String::new(),
            proxy: String::new(),
            models: Vec::new(),
        });
        let (view, cx) = cx.add_window_view(|_window, cx| {
            cx.set_global(super::super::ThemeGlobal(Theme::light()));
            cx.set_global(super::super::DictationStatusGlobal(super::super::DictationStatus::Ready));
            let view = cx.new(|cx| SettingsView::new(cfg.clone(), cx));
            Harness { view }
        });
        cx.run_until_parked();
        // The provider fields live in the "Провайдеры" section of the modal.
        let inner = cx.update(|_, app| view.read(app).view.clone());
        cx.update(|_, app| inner.update(app, |v, _| v.section = Section::Providers));
        cx.run_until_parked();

        // Typing in the api key field saves to the config file.
        let (api_key, add_model) = cx.update(|_, app| {
            let v = view.read(app).view.read(app);
            (v.providers[0].api_key.clone(), v.providers[0].add_model.clone())
        });
        let focus = cx.update(|_, app| api_key.read(app).focus_handle(app));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.simulate_input("sk-test-123");
        cx.run_until_parked();
        let saved = crate::config::Config::load().unwrap();
        assert_eq!(saved.providers[0].api_key, "sk-test-123");

        // Enter in the add-model field: adds the model, picks it as the default (the only one)
        // and clears the input.
        let focus = cx.update(|_, app| add_model.read(app).focus_handle(app));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.simulate_input("gpt-test");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let saved = crate::config::Config::load().unwrap();
        assert_eq!(saved.providers[0].models[0].id, "gpt-test");
        assert_eq!(saved.models.default.as_ref().map(|m| m.model.clone()), Some("gpt-test".into()));
        let cleared = cx.update(|_, app| add_model.read(app).text.clone());
        assert_eq!(cleared, "", "the model input clears after Enter");
    }
}
