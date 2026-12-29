//! Small reusable UI pieces: icons, buttons, a text field (single- and multi-line) and a slider.

use gpui::{
    canvas, div, point, AnimationExt, App, Bounds, Context, CursorStyle, DispatchPhase, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
    SharedString, Styled, TextRun, Window, prelude::*,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use super::theme::Theme;
use super::scale::{spx, tpx};

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

/// Stroke icons (24×24 viewBox); GPUI renders SVG as an alpha mask tinted with the text colour.
macro_rules! icon_bytes {
    ($name:ident, $body:expr) => {
        pub fn $name() -> gpui::Svg {
            gpui::svg().data(
                format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"black\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</svg>",
                    $body
                )
                .as_bytes(),
            )
        }
    };
}

icon_bytes!(icon_mic, "<rect x=\"9\" y=\"2\" width=\"6\" height=\"12\" rx=\"3\"/><path d=\"M5 10a7 7 0 0 0 14 0\"/><path d=\"M12 17v4\"/>");
icon_bytes!(icon_send, "<path d=\"M12 19V5\"/><path d=\"m5 12 7-7 7 7\"/>");
icon_bytes!(icon_plus, "<path d=\"M12 5v14M5 12h14\"/>");
icon_bytes!(icon_settings, "<path d=\"M21 4h-7M10 4H3M21 12h-9M8 12H3M21 20h-5M12 20H3M14 2v4M8 10v4M16 18v4\"/>");
icon_bytes!(icon_sun, "<circle cx=\"12\" cy=\"12\" r=\"4\"/><path d=\"M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4\"/>");
icon_bytes!(icon_moon, "<path d=\"M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z\"/>");
icon_bytes!(icon_back, "<path d=\"M19 12H5m7 7-7-7 7-7\"/>");
icon_bytes!(icon_check, "<path d=\"M20 6 9 17l-5-5\"/>");
icon_bytes!(icon_x, "<path d=\"M18 6 6 18M6 6l12 12\"/>");
icon_bytes!(icon_plan, "<path d=\"M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01\"/>");
icon_bytes!(icon_trash, "<path d=\"M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6\"/>");
icon_bytes!(icon_exam, "<path d=\"M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z\"/><path d=\"M14 2v6h6M9 15l2 2 4-4\"/>");
icon_bytes!(icon_paperclip, "<path d=\"m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48\"/>");
icon_bytes!(icon_search_web, "<circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"M2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z\"/>");
icon_bytes!(icon_resume, "<path d=\"M5 12h14M13 6l6 6-6 6\"/>");
icon_bytes!(icon_home, "<path d=\"M3 11 12 3l9 8v10a1 1 0 0 1-1 1h-5v-7h-6v7H4a1 1 0 0 1-1-1z\"/>");
icon_bytes!(icon_collapse, "<path d=\"m15 18-6-6 6-6\"/>");
icon_bytes!(icon_expand, "<path d=\"m9 18 6-6-6-6\"/>");
icon_bytes!(icon_chevron_down, "<path d=\"m6 9 6 6 6-6\"/>");
icon_bytes!(icon_practice, "<path d=\"M4 12a8 8 0 0 1 13.7-5.7L20 8\"/><path d=\"M20 3v5h-5\"/><path d=\"M20 12a8 8 0 0 1-13.7 5.7L4 16\"/><path d=\"M4 21v-5h5\"/>");
icon_bytes!(icon_clock, "<circle cx=\"12\" cy=\"12\" r=\"9\"/><path d=\"M12 7v5l3 2\"/>");
icon_bytes!(icon_book, "<path d=\"M4 19.5A2.5 2.5 0 0 1 6.5 17H20\"/><path d=\"M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z\"/>");
icon_bytes!(icon_chat, "<path d=\"M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z\"/>");
icon_bytes!(icon_download, "<path d=\"M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4\"/><path d=\"m7 10 5 5 5-5\"/><path d=\"M12 15V3\"/>");

/// A tinted icon of the given size.
pub fn icon(svg: gpui::Svg, color: gpui::Rgba, size: Pixels) -> gpui::Svg {
    svg.w(size).h(size).text_color(color)
}

struct TooltipView {
    text: String,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<super::ThemeGlobal>().0.clone();
        div()
            .px_2()
            .py(spx(4.))
            .rounded(spx(6.))
            .bg(theme.ink)
            .text_color(theme.paper)
            .text_size(tpx(12.))
            .line_height(tpx(16.))
            .shadow_md()
            .child(self.text.clone())
    }
}

/// Hover tooltip builder for `.tooltip(...)`.
pub fn tooltip(text: impl Into<String>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_window, cx| cx.new(|_| TooltipView { text: text.clone() }).into()
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Ghost,
    Outline,
    Danger,
}

pub fn button(id: &'static str, theme: &Theme, kind: ButtonKind) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id)
        .px_4()
        .py_2()
        .rounded(Theme::radius_sm())
        .text_size(tpx(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor(CursorStyle::PointingHand)
        .flex()
        .items_center()
        .justify_center()
        .gap_2();
    match kind {
        // Hover/pressed styles only adjust what the rest state already has, so text and
        // background never collapse into one colour.
        ButtonKind::Primary => base.bg(theme.accent).text_color(theme.accent_ink).hover(|s| s.opacity(0.9)).active(|s| s.opacity(0.75)),
        ButtonKind::Ghost => base.text_color(theme.ink).hover(|s| s.bg(theme.paper2)).active(|s| s.bg(theme.line)),
        ButtonKind::Outline => base.border_1().border_color(theme.line2).text_color(theme.ink).hover(|s| s.bg(theme.paper2)).active(|s| s.bg(theme.line)),
        ButtonKind::Danger => base.text_color(theme.bad).hover(|s| s.bg(theme.paper2)).active(|s| s.bg(theme.line)),
    }
}

/// Microphone button. While recording, an animated ripple runs around it (like Siri),
/// so it is obvious the sound is being captured.
pub fn mic_button<D, U>(
    id: &'static str,
    theme: &Theme,
    active: bool,
    size: Pixels,
    on_down: D,
    on_up: U,
) -> gpui::AnyElement
where
    D: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    U: Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
{
    let mut button = div()
        .id(id)
        .size(size)
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorStyle::PointingHand)
        .when(active, |d| d.bg(theme.bad).text_color(gpui::rgb(0xffffff)))
        .when(!active, |d| d.text_color(theme.ink_dim).hover(|st| st.bg(theme.paper2)))
        .on_mouse_down(MouseButton::Left, move |event, window, cx| on_down(event, window, cx))
        .on_mouse_up(MouseButton::Left, move |event, window, cx| on_up(event, window, cx))
        .child(icon(icon_mic(), if active { gpui::rgb(0xffffff) } else { theme.ink_dim }, size * 0.47));
    if !active {
        return button.into_any_element();
    }
    let color = theme.bad;
    button = button.relative();
    button
        .child(
            div()
                .absolute()
                .inset_0()
                .with_animation(
                    gpui::ElementId::Name(format!("mic-anim-{id}").into()),
                    gpui::Animation::new(std::time::Duration::from_millis(1800)).repeat_synced(),
                    move |el, t| {
                        // Two ripples expanding out of phase, painted directly so the
                        // button does not relayout on every animation frame.
                        el.child(
                            canvas(
                                |_bounds, _window, _cx| {},
                                move |bounds, _state, window, _cx| {
                                    let center = bounds.center();
                                    let base = bounds.size.width * 0.5;
                                    for phase in [0.0f32, 0.5] {
                                        let p = ((t + phase) % 1.0 + 1.0) % 1.0;
                                        let radius = base + p * spx(9.);
                                        let ring = Bounds::new(center - point(radius, radius), gpui::size(radius * 2., radius * 2.));
                                        let alpha = (1.0 - p) * 0.55;
                                        window.paint_quad(gpui::PaintQuad {
                                            bounds: ring,
                                            corner_radii: radius.into(),
                                            background: color.opacity(0.0).into(),
                                            border_widths: spx(2.).into(),
                                            border_color: color.opacity(alpha).into(),
                                            border_style: gpui::BorderStyle::Solid,
                                        });
                                    }
                                },
                            )
                            .size_full(),
                        )
                    },
                ),
        )
        .into_any_element()
}

/// Round icon button used in the composer.
pub fn icon_button(id: &'static str, theme: &Theme, active: bool, color: gpui::Rgba) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(spx(36.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorStyle::PointingHand)
        .when(active, |d| d.bg(theme.bad).text_color(gpui::rgb(0xffffff)))
        .when(!active, |d| d.text_color(color).hover(|s| s.bg(theme.paper2)).active(|s| s.bg(theme.line)))
}

// ---------------------------------------------------------------------------
// Text field
// ---------------------------------------------------------------------------

pub struct TextField {
    pub text: String,
    cursor: usize,
    selection_anchor: Option<usize>,
    dragging: bool,
    pub placeholder: String,
    pub masked: bool,
    pub multi_line: bool,
    /// `Enter` submits (`Shift+Enter` inserts a newline); otherwise `Enter` inserts a newline.
    pub submit_on_enter: bool,
    pub font_size: Pixels,
    pub disabled: bool,
    pub on_change: Option<Box<dyn FnMut(&str, &mut Window, &mut App)>>,
    pub on_submit: Option<Box<dyn FnMut(&str, &mut Window, &mut App)>>,
    pub on_escape: Option<Box<dyn FnMut(&mut Window, &mut App)>>,
    focus: FocusHandle,
    layout: Rc<RefCell<Option<LayoutInfo>>>,
    /// Horizontal auto-scroll of single-line fields (keeps the caret visible).
    scroll_x: Rc<Cell<Pixels>>,
}

/// Where the text was last laid out, for caret placement and click mapping.
struct LayoutInfo {
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    /// Per logical line: byte offset of the line start in the display text and its shaped layout.
    lines: Vec<(usize, gpui::WrappedLine)>,
    rows_before: Vec<usize>,
    /// How far the text is shifted left (single-line fields only).
    scroll_x: Pixels,
}

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(cx: &mut Context<Self>, placeholder: &str) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            selection_anchor: None,
            dragging: false,
            placeholder: placeholder.to_string(),
            masked: false,
            multi_line: false,
            submit_on_enter: true,
            font_size: tpx(14.),
            disabled: false,
            on_change: None,
            on_submit: None,
            on_escape: None,
            focus: cx.focus_handle(),
            layout: Rc::new(RefCell::new(None)),
            scroll_x: Rc::new(Cell::new(spx(0.))),
        }
    }

    pub fn multi_line(mut self) -> Self {
        self.multi_line = true;
        self
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = text.to_string();
        self.cursor = self.text.len();
        self.selection_anchor = None;
        self.dragging = false;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.cursor = 0;
        self.selection_anchor = None;
        self.dragging = false;
        cx.notify();
    }

    fn selection_range(&self) -> Option<Range<usize>> {
        let anchor = self.selection_anchor?;
        if self.masked || anchor == self.cursor {
            return None;
        }
        let start = anchor.min(self.cursor).min(self.text.len());
        let end = anchor.max(self.cursor).min(self.text.len());
        (start < end).then_some(start..end)
    }

    fn take_selection_range(&mut self) -> Option<Range<usize>> {
        let range = self.selection_range();
        self.selection_anchor = None;
        range
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn display(&self) -> SharedString {
        if self.masked {
            SharedString::from("•".repeat(self.text.chars().count()))
        } else if self.multi_line && self.text.ends_with('\n') {
            // Keep an empty last line visible.
            SharedString::from(format!("{} ", self.text))
        } else {
            SharedString::from(self.text.clone())
        }
    }

    fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            let filtered: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            self.text.push_str(&filtered);
            self.cursor = self.text.len();
        } else {
            if let Some(range) = self.take_selection_range() {
                self.text.replace_range(range.clone(), "");
                self.cursor = range.start;
            }
            let at = self.cursor.min(self.text.len());
            self.text.insert_str(at, text);
            self.cursor = at + text.len();
            self.selection_anchor = None;
        }
        self.changed(window, cx);
    }

    fn delete_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if range.start >= range.end || range.end > self.text.len() {
            return;
        }
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.selection_anchor = None;
        self.dragging = false;
        self.changed(window, cx);
    }

    fn copy_selection(&self, cx: &mut App) -> bool {
        let Some(range) = self.selection_range() else { return false };
        if let Some(text) = self.text.get(range) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string()));
            return true;
        }
        false
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(f) = self.on_change.as_mut() {
            f(&self.text, window, cx);
        }
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text[..offset].chars().next_back().map(|c| offset - c.len_utf8()).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text[offset..].chars().next().map(|c| offset + c.len_utf8()).unwrap_or(self.text.len())
    }

    /// Byte offset of the start of the word (or preceding whitespace run) before `offset`.
    fn prev_word_start(&self, offset: usize) -> usize {
        let mut i = offset;
        while i > 0 {
            let prev = self.previous_boundary(i);
            if self.text[prev..i].chars().next().is_some_and(is_word_char) {
                break;
            }
            i = prev;
        }
        while i > 0 {
            let prev = self.previous_boundary(i);
            if !self.text[prev..i].chars().next().is_some_and(is_word_char) {
                break;
            }
            i = prev;
        }
        i
    }

    /// Byte offset of the end of the word after `offset` (skipping separators first).
    fn next_word_end(&self, offset: usize) -> usize {
        let mut i = offset;
        while i < self.text.len() && !self.text[i..].chars().next().is_some_and(is_word_char) {
            i = self.next_boundary(i);
        }
        while i < self.text.len() && self.text[i..].chars().next().is_some_and(is_word_char) {
            i = self.next_boundary(i);
        }
        i
    }

    fn line_start(&self, offset: usize) -> usize {
        self.text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn line_end(&self, offset: usize) -> usize {
        self.text[offset..].find('\n').map(|i| i + offset).unwrap_or(self.text.len())
    }

    /// Byte offset one visual row up/down from the cursor, keeping the horizontal position.
    fn vertical_offset(&self, direction: i32) -> Option<usize> {
        let info = self.layout.borrow();
        let info = info.as_ref()?;
        let (x, y) = info.position_of(self.cursor)?;
        let target_y = y + info.line_height * direction as f32;
        if target_y < spx(0.) || target_y >= info.bounds.size.height {
            return None;
        }
        Some(info.offset_at(point(x, target_y)).min(self.text.len()))
    }

    fn handle_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.platform || ks.modifiers.control;
        let shift = ks.modifiers.shift;
        match ks.key.as_str() {
            "backspace" => {
                if self.masked {
                    self.cursor = self.text.len();
                }
                if let Some(range) = self.take_selection_range() {
                    self.delete_range(range, window, cx);
                } else {
                    let start = if ctrl { self.prev_word_start(self.cursor) } else { self.previous_boundary(self.cursor) };
                    if start < self.cursor {
                        self.delete_range(start..self.cursor, window, cx);
                    }
                }
            }
            "delete" => {
                if self.masked {
                    self.cursor = self.text.len();
                }
                if let Some(range) = self.take_selection_range() {
                    self.delete_range(range, window, cx);
                } else {
                    let end = if ctrl { self.next_word_end(self.cursor) } else { self.next_boundary(self.cursor) };
                    self.delete_range(self.cursor..end, window, cx);
                }
            }
            "left" | "right" if !self.masked => {
                let left = ks.key == "left";
                let target = if left {
                    if ctrl { self.prev_word_start(self.cursor) } else { self.previous_boundary(self.cursor) }
                } else if ctrl {
                    self.next_word_end(self.cursor)
                } else {
                    self.next_boundary(self.cursor)
                };
                if shift {
                    if self.selection_anchor.is_none() {
                        self.selection_anchor = Some(self.cursor);
                    }
                    self.cursor = target;
                } else if let Some(range) = self.take_selection_range() {
                    self.cursor = if left { range.start } else { range.end };
                } else {
                    self.cursor = target;
                }
            }
            "home" | "end" if !self.masked => {
                let target = if ks.key == "home" { if ctrl { 0 } else { self.line_start(self.cursor) } } else if ctrl { self.text.len() } else { self.line_end(self.cursor) };
                if shift {
                    if self.selection_anchor.is_none() {
                        self.selection_anchor = Some(self.cursor);
                    }
                } else {
                    self.selection_anchor = None;
                }
                self.cursor = target;
            }
            "up" | "down" if self.multi_line && !self.masked => {
                let delta = if ks.key == "up" { -1 } else { 1 };
                if let Some(offset) = self.vertical_offset(delta) {
                    if shift {
                        if self.selection_anchor.is_none() {
                            self.selection_anchor = Some(self.cursor);
                        }
                    } else {
                        self.selection_anchor = None;
                    }
                    self.cursor = offset;
                }
            }
            "enter" => {
                if self.submit_on_enter && !shift {
                    if let Some(f) = self.on_submit.as_mut() {
                        f(&self.text, window, cx);
                    }
                } else if self.multi_line {
                    self.insert("\n", window, cx);
                }
            }
            "escape" => {
                self.selection_anchor = None;
                self.dragging = false;
                if let Some(f) = self.on_escape.as_mut() {
                    f(window, cx);
                }
            }
            "c" | "C" if ctrl => {
                self.copy_selection(cx);
            }
            "x" | "X" if ctrl => {
                self.copy_selection(cx);
                if let Some(range) = self.take_selection_range() {
                    self.delete_range(range, window, cx);
                }
            }
            "v" | "V" if ctrl => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let text = if self.multi_line { text } else { text.replace(['\n', '\r'], " ") };
                    self.insert(&text, window, cx);
                }
            }
            "a" | "A" if ctrl => {
                if !self.masked {
                    self.selection_anchor = Some(0);
                    self.cursor = self.text.len();
                }
            }
            _ => {
                if ctrl {
                    return;
                }
                if let Some(ch) = ks.key_char.as_ref() {
                    if self.multi_line || !ch.contains('\n') {
                        self.insert(ch, window, cx);
                    }
                }
            }
        }
        window.prevent_default();
        cx.notify();
    }

    fn click(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if self.masked {
            self.cursor = self.text.len();
            self.selection_anchor = None;
            self.dragging = false;
        } else if let Some(info) = self.layout.borrow().as_ref() {
            if let Some(local) = info.bounds.localize(&position) {
                self.cursor = info.offset_at(point(local.x + info.scroll_x, local.y)).min(self.text.len());
                self.selection_anchor = Some(self.cursor);
                self.dragging = true;
            }
        }
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.dragging || self.masked {
            return;
        }
        if let Some(info) = self.layout.borrow().as_ref() {
            let local = info.bounds.localize(&position).or_else(|| {
                // Extend the selection to the nearest edge when dragging outside the field.
                Some(point(
                    position.x.clamp(info.bounds.left(), info.bounds.right()) - info.bounds.origin.x,
                    position.y.clamp(info.bounds.top(), info.bounds.bottom()) - info.bounds.origin.y,
                ))
            });
            if let Some(local) = local {
                let cursor = info.offset_at(point(local.x + info.scroll_x, local.y)).min(self.text.len());
                if cursor != self.cursor {
                    self.cursor = cursor;
                    cx.notify();
                }
            }
        }
    }
}

impl LayoutInfo {
    /// Caret position relative to the field's top-left corner for a byte offset in the display text.
    fn position_of(&self, offset: usize) -> Option<(Pixels, Pixels)> {
        let (line_index, (line_start, line)) = self
            .lines
            .iter()
            .enumerate()
            .find(|(_, (start, l))| offset <= start + l.text.len())
            .unwrap_or((self.lines.len().saturating_sub(1), self.lines.last()?));
        let in_line = offset.saturating_sub(*line_start).min(line.text.len());
        let (segment, segment_x) = segment_for_offset(line, in_line);
        let x = line.unwrapped_layout.x_for_index(in_line) - segment_x;
        Some((x, self.line_height * (self.rows_before[line_index] + segment) as f32))
    }

    /// Byte offset in the display text for a point relative to the field's top-left corner.
    fn offset_at(&self, local: Point<Pixels>) -> usize {
        let row = (local.y / self.line_height).floor().max(0.0) as usize;
        for (i, (start, line)) in self.lines.iter().enumerate() {
            let first = self.rows_before[i];
            let rows = line.wrap_boundaries.len() + 1;
            if row >= first && row < first + rows {
                let segment = row - first;
                let x = local.x + segment_start_x(line, segment);
                let in_line = line.unwrapped_layout.closest_index_for_x(x).min(line.text.len());
                return start + in_line;
            }
        }
        self.lines.last().map(|(s, l)| s + l.text.len()).unwrap_or(0)
    }
}

fn segment_start_x(line: &gpui::WrappedLine, segment: usize) -> Pixels {
    if segment == 0 {
        return spx(0.);
    }
    let b = &line.wrap_boundaries[segment - 1];
    let run = &line.unwrapped_layout.runs[b.run_ix];
    run.glyphs.get(b.glyph_ix).map(|g| g.position.x).unwrap_or(line.unwrapped_layout.width)
}

fn segment_for_offset(line: &gpui::WrappedLine, offset: usize) -> (usize, Pixels) {
    let mut result = (0, spx(0.));
    for (i, b) in line.wrap_boundaries.iter().enumerate() {
        let run = &line.unwrapped_layout.runs[b.run_ix];
        let boundary_offset = run.glyphs.get(b.glyph_ix).map(|g| g.index).unwrap_or(line.text.len());
        if boundary_offset <= offset {
            result = (i + 1, run.glyphs.get(b.glyph_ix).map(|g| g.position.x).unwrap_or(line.unwrapped_layout.width));
        } else {
            break;
        }
    }
    result
}

/// Characters that make up a "word" for Ctrl+Backspace / Ctrl+Arrow navigation.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn run_for(window: &Window, len: usize, color: gpui::Hsla) -> TextRun {
    let style = window.text_style();
    TextRun {
        len,
        font: gpui::Font { family: style.font_family.clone(), features: style.font_features.clone(), fallbacks: style.font_fallbacks.clone(), weight: style.font_weight, style: style.font_style },
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// Shape the display text into wrapped logical lines at the given width.
fn shape(window: &Window, text: &SharedString, font_size: Pixels, wrap_width: Option<Pixels>) -> Vec<gpui::WrappedLine> {
    let run = run_for(window, text.len(), gpui::black());
    window.text_system().shape_text(text.clone(), font_size, &[run], wrap_width, None).unwrap_or_default().into_iter().collect()
}

impl Render for TextField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<super::ThemeGlobal>().0.clone();
        let entity = cx.entity();
        let layout = self.layout.clone();
        let display = self.display();
        let placeholder = self.placeholder.clone();
        let line_height = self.font_size * 1.45;
        let font_size = self.font_size;
        let empty = self.text.is_empty();
        let focused = self.focus.is_focused(_window);
        let cursor = self.cursor.min(self.text.len());

        // Single-line fields shift their text left so the caret stays visible; the outer
        // div clips the overflow (long tokens no longer paint over neighbouring elements).
        let scroll = if self.multi_line { spx(0.) } else { self.scroll_x.get() };
        let highlights: Vec<(Range<usize>, gpui::HighlightStyle)> = self
            .selection_range()
            .map(|range| {
                vec![(
                    range,
                    gpui::HighlightStyle { background_color: Some(theme.selection.into()), ..Default::default() },
                )]
            })
            .unwrap_or_default();
        let text_content: gpui::AnyElement = if highlights.is_empty() {
            div().child(display.clone()).into_any_element()
        } else {
            gpui::StyledText::new(display.clone()).with_highlights(highlights).into_any_element()
        };
        let text_block = if empty && !placeholder.is_empty() {
            div()
                .w_full()
                .text_size(font_size)
                .line_height(line_height)
                .text_color(theme.ink_faint)
                .when(!self.multi_line, |d| d.whitespace_nowrap())
                .child(crate::lang::tr(&placeholder))
                .into_any_element()
        } else {
            div()
                .w_full()
                .ml(-scroll)
                .text_size(font_size)
                .line_height(line_height)
                .text_color(theme.ink)
                .when(!self.multi_line, |d| d.whitespace_nowrap())
                .when(empty, |d| d.min_h(line_height))
                .child(text_content)
                .into_any_element()
        };

        // Overlay: shapes the text exactly like the block above to place the caret and map clicks.
        let layout_for_paint = layout.clone();
        let placeholder_for_paint = placeholder.clone();
        let scroll_cell = self.scroll_x.clone();
        let multi_line = self.multi_line;
        let overlay = canvas(
            move |bounds, window, _cx| {
                let lines = shape(window, &display, font_size, if multi_line { Some(bounds.size.width) } else { None });
                let mut starts = Vec::with_capacity(lines.len());
                let mut start = 0;
                for line in &lines {
                    starts.push(start);
                    start += line.text.len() + 1;
                }
                let mut rows_before = Vec::with_capacity(lines.len());
                let mut acc = 0;
                for line in &lines {
                    rows_before.push(acc);
                    acc += line.wrap_boundaries.len() + 1;
                }
                let mut info = LayoutInfo { bounds, line_height, lines: starts.into_iter().zip(lines).collect(), rows_before, scroll_x: scroll_cell.get() };
                if !multi_line {
                    // Keep the caret inside the visible area of a single-line field.
                    let content_w = info.lines.iter().map(|(_, l)| l.unwrapped_layout.width).max().unwrap_or_default();
                    if let Some((caret_x, _)) = info.position_of(cursor) {
                        let visible = bounds.size.width;
                        let mut scroll = info.scroll_x;
                        if caret_x - scroll > visible - spx(6.) {
                            scroll = caret_x - visible + spx(6.);
                        }
                        if caret_x - scroll < spx(6.) {
                            scroll = (caret_x - spx(6.)).max(spx(0.));
                        }
                        scroll = scroll.min((content_w - visible).max(spx(0.))).max(spx(0.));
                        info.scroll_x = scroll;
                        scroll_cell.set(scroll);
                    }
                }
                *layout.borrow_mut() = Some(info);
                window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
            },
            move |bounds, _hitbox, window, cx| {
                if !focused || (empty && placeholder_for_paint.is_empty()) {
                    return;
                }
                let info = layout_for_paint.borrow();
                let Some(info) = info.as_ref() else { return };
                let offset = if empty { 0 } else { cursor };
                let (x, y) = info.position_of(offset).unwrap_or((spx(0.), spx(0.)));
                let theme = cx.global::<super::ThemeGlobal>().0.clone();
                window.paint_quad(gpui::outline(Bounds::new(bounds.origin + point(x - info.scroll_x - spx(0.5), y), gpui::size(spx(1.5), line_height)), theme.ink, gpui::BorderStyle::Solid));
                window.on_mouse_event({
                    let entity = entity.clone();
                    let bounds = bounds;
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && bounds.contains(&event.position) {
                            entity.update(cx, |field, cx| field.click(event.position, window, cx));
                        }
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        div()
            .id("text-field")
            .w_full()
            .relative()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus)
            .key_context("TextField")
            .tab_index(0)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.handle_key(event, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, window, cx| this.click(event.position, window, cx)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| this.drag_to(event.position, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.dragging {
                    this.dragging = false;
                    cx.notify();
                }
            }))
            .child(text_block)
            .child(overlay)
    }
}

// ---------------------------------------------------------------------------
// Slider (confidence)
// ---------------------------------------------------------------------------

/// Value for a position on a slider track spanning `range`.
fn value_at(range: (u8, u8), bounds: Bounds<Pixels>, x: Pixels) -> u8 {
    let fraction = ((x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0);
    (range.0 as f32 + fraction * (range.1 as f32 - range.0 as f32)).round() as u8
}

/// A horizontal slider. Click or drag on the track to set the value;
/// the value snaps to the nearest of `stops` on release.
pub struct Slider {
    pub value: u8,
    pub stops: Vec<u8>,
    pub on_change: Option<Box<dyn FnMut(u8, &mut Window, &mut App)>>,
    /// Fired once when the handle is released (or after a plain click) — use for actions
    /// that should not run on every drag step.
    pub on_commit: Option<Box<dyn FnMut(u8, &mut Window, &mut App)>>,
    dragging: bool,
}

impl Slider {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self { value: 50, stops: vec![0, 30, 50, 70, 90, 100], on_change: None, on_commit: None, dragging: false }
    }

    /// The value range the track maps to (from the stops).
    fn range(&self) -> (u8, u8) {
        (*self.stops.iter().min().unwrap_or(&0), *self.stops.iter().max().unwrap_or(&100))
    }

    fn set_value(&mut self, value: u8, snap: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = if snap {
            *self.stops.iter().min_by_key(|s| (**s as i32 - value as i32).abs()).unwrap_or(&50)
        } else {
            value
        };
        if self.value != value {
            self.value = value;
            if let Some(f) = self.on_change.as_mut() {
                f(value, window, cx);
            }
        }
        cx.notify();
    }
}

impl Render for Slider {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (min, max) = self.range();
        let frac = if max == min { 0. } else { (self.value as f32 - min as f32) / (max as f32 - min as f32) };
        let entity = cx.entity();
        let dragging = self.dragging;
        div()
            .w_full()
            .h(spx(28.))
            .flex()
            .items_center()
            .cursor(CursorStyle::PointingHand)
            .child(
                div().w_full().relative().h(spx(28.)).child(
                    canvas(
                        |_bounds, window, _cx| window.insert_hitbox(_bounds, gpui::HitboxBehavior::Normal),
                        move |bounds, hitbox, window, cx| {
                            let theme = cx.global::<super::ThemeGlobal>().0.clone();
                            let track = Bounds::new(bounds.origin + point(spx(0.), (bounds.size.height - spx(4.)) / 2.), gpui::size(bounds.size.width, spx(4.)));
                            window.paint_quad(gpui::fill(track, theme.line2).corner_radii(spx(2.)));
                            window.paint_quad(gpui::fill(Bounds::new(track.origin, gpui::size(track.size.width * frac, spx(4.))), theme.accent).corner_radii(spx(2.)));
                            let knob_x = track.origin.x + track.size.width * frac;
                            let knob = Bounds::new(point(knob_x - spx(9.), bounds.origin.y + bounds.size.height / 2. - spx(9.)), gpui::size(spx(18.), spx(18.)));
                            window.paint_quad(gpui::PaintQuad { bounds: knob, corner_radii: spx(9.).into(), background: theme.card.into(), border_widths: spx(1.5).into(), border_color: theme.ink.into(), border_style: gpui::BorderStyle::Solid });
                            window.on_mouse_event({
                                let entity = entity.clone();
                                let hitbox = hitbox.clone();
                                let value_range = (min, max);
                                let knob_x = knob_x;
                                move |event: &MouseDownEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                                        // Pressing the knob itself grabs it without moving the
                                        // value; pressing the track jumps to the press position.
                                        let on_knob = (event.position.x - knob_x).abs() <= spx(11.);
                                        let v = value_at(value_range, bounds, event.position.x);
                                        entity.update(cx, |s, cx| {
                                            s.dragging = true;
                                            if !on_knob {
                                                s.set_value(v, false, window, cx);
                                            }
                                        });
                                    }
                                }
                            });
                            window.on_mouse_event({
                                let entity = entity.clone();
                                let value_range = (min, max);
                                move |event: &MouseMoveEvent, _phase, window, cx| {
                                    let dragging = entity.read(cx).dragging;
                                    if dragging {
                                        let v = value_at(value_range, bounds, event.position.x);
                                        entity.update(cx, |s, cx| s.set_value(v, false, window, cx));
                                    }
                                }
                            });
                            window.on_mouse_event({
                                let entity = entity.clone();
                                move |_event: &MouseUpEvent, _phase, window, cx| {
                                    let v = entity.read(cx).value;
                                    entity.update(cx, |s, cx| {
                                        if s.dragging {
                                            s.dragging = false;
                                            s.set_value(v, true, window, cx);
                                            if let Some(f) = s.on_commit.as_mut() {
                                                f(s.value, window, cx);
                                            }
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .size_full(),
                ),
            )
            .when(dragging, |d| d.bg(gpui::transparent_black()))
    }
}
