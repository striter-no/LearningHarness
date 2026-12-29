//! Renders the markdown block tree with GPUI: text runs in a wrapping flex row so that
//! inline code and rendered formulas (SVG masks) flow with the words. Display formulas
//! and tables keep their natural width and scroll horizontally inside a slim scrollbar.

use gpui::{
    canvas, div, point, relative, size, AnyElement, App, Bounds, DispatchPhase, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, ScrollHandle,
    StatefulInteractiveElement, Styled, TextAlign, prelude::FluentBuilder,
};
use pulldown_cmark::Alignment;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use super::scale::{font_factor, spx, tpx};
use super::selection::SelectionState;
use super::theme::{Theme, MONO};
use crate::markdown::{Block, Inline, InlineKind};

struct HScrollState {
    handle: ScrollHandle,
    dragging: Cell<bool>,
    drag_start_x: Cell<Pixels>,
    drag_start_scroll: Cell<Pixels>,
}

impl HScrollState {
    fn new() -> Self {
        Self {
            handle: ScrollHandle::new(),
            dragging: Cell::new(false),
            drag_start_x: Cell::new(spx(0.)),
            drag_start_scroll: Cell::new(spx(0.)),
        }
    }
}

/// Shared cache of rendered formulas so views do not re-typeset on every frame,
/// and of horizontal scroll positions for wide tables/formulas.
#[derive(Clone)]
pub(crate) struct FigureData {
    pub(crate) bytes: Arc<[u8]>,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

#[derive(Default)]
pub struct MathCache {
    hits: RefCell<HashMap<(String, bool, u32), Option<Arc<crate::tex::Formula>>>>,
    scrolls: RefCell<HashMap<u64, Rc<HScrollState>>>,
    pub(crate) selection: Rc<SelectionState>,
    figure_dir: RefCell<Option<PathBuf>>,
    figures: RefCell<HashMap<String, Option<FigureData>>>,
}

pub(crate) struct DocBuild {
    pub(crate) id: u64,
    pub(crate) text: String,
    pub(crate) selection: Option<Rc<SelectionState>>,
}

impl DocBuild {
    pub(crate) fn new(id: u64, math: &MathCache) -> Self {
        Self { id, text: String::new(), selection: Some(math.selection.clone()) }
    }

    /// A document that is not mouse-selectable (labels, options, plan entries).
    pub(crate) fn new_plain(id: u64) -> Self {
        Self { id, text: String::new(), selection: None }
    }

    pub(crate) fn push_span(&mut self, text: &str) -> Range<usize> {
        let start = self.text.len();
        self.text.push_str(text);
        start..self.text.len()
    }

    pub(crate) fn finish(&self) {
        if let Some(selection) = &self.selection {
            selection.set_doc(self.id, self.text.clone());
        }
    }
}

fn offset_at_x(bounds: Bounds<Pixels>, x: Pixels, char_bounds: &[usize]) -> usize {
    let width = bounds.size.width.max(spx(1.));
    let frac = ((x - bounds.origin.x) / width).clamp(0., 1.);
    let chars = char_bounds.len().saturating_sub(1);
    let index = (frac * chars as f32).round() as usize;
    char_bounds[index.min(chars)]
}

/// Wrap a text atom so it can be selected with the mouse and copied (Ctrl+C /
/// automatically on release). The selection highlight is rendered via a text run
/// background, so it composes with bold/italic/code/link styles.
#[allow(clippy::too_many_arguments)]
fn selectable_span(
    word: String,
    range: Range<usize>,
    base: gpui::Div,
    doc_id: u64,
    selection: Option<Rc<SelectionState>>,
    theme: &Theme,
    link: Option<String>,
) -> AnyElement {
    let Some(selection) = selection else {
        if let Some(url) = link {
            let url = url.clone();
            return base
                .id(gpui::ElementId::Name(format!("link-{}-{}", url.len(), word.len()).into()))
                .cursor(gpui::CursorStyle::PointingHand)
                .on_click(move |_event, _window, cx: &mut App| cx.open_url(&url))
                .child(word)
                .into_any_element();
        }
        return base.child(word).into_any_element();
    };
    let start = range.start;
    let atom_id = mix(doc_id ^ 0x5e1ec7, start as u64);
    let char_bounds: Vec<usize> = word.char_indices().map(|(i, _)| i).chain(std::iter::once(word.len())).collect();
    let char_bounds = Rc::new(char_bounds);
    let mut el = base
        .id(gpui::ElementId::Name(format!("sel-{doc_id:x}-{start}").into()))
        .relative();
    if let Some(url) = link {
        let url = url.clone();
        el = el
            .cursor(gpui::CursorStyle::PointingHand)
            .on_click(move |_event, _window, cx: &mut App| cx.open_url(&url));
    }
    let local = selection.local_range(doc_id, &range);
    let record_state = selection.clone();
    let record_canvas = canvas(
        move |bounds, _window, _cx| record_state.record_bounds(atom_id, bounds),
        |_bounds, _state, _window, _cx| {},
    );
    let down_state = selection.clone();
    let down_chars = char_bounds.clone();
    let move_state = selection.clone();
    let move_chars = char_bounds.clone();
    let up_state = selection.clone();
    el = el
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let offset = down_state
                .bounds(atom_id)
                .map(|bounds| offset_at_x(bounds, event.position.x, &down_chars))
                .unwrap_or(0);
            down_state.begin(doc_id, start + offset, window, cx);
        })
    .on_mouse_move(move |event, _window, cx| {
        if !move_state.is_dragging() {
            return;
        }
        if let Some(bounds) = move_state.bounds(atom_id) {
            let offset = offset_at_x(bounds, event.position.x, &move_chars);
            move_state.update(doc_id, start + offset, cx);
        }
    })
    .on_mouse_up(MouseButton::Left, move |_event, _window, cx| up_state.finish(cx));
    if let Some(local) = local {
        let styled = gpui::StyledText::new(word.clone()).with_highlights(vec![(
            local,
            gpui::HighlightStyle { background_color: Some(theme.selection.into()), ..Default::default() },
        )]);
        el = el.child(styled);
    } else {
        el = el.child(word);
    }
    el.child(record_canvas.absolute().top_0().left_0().size_full()).into_any_element()
}

impl MathCache {
    fn get(&self, latex: &str, display: bool, size: f32) -> Option<Arc<crate::tex::Formula>> {
        let key = (latex.to_string(), display, size.to_bits());
        if let Some(hit) = self.hits.borrow().get(&key) {
            return hit.clone();
        }
        let rendered = crate::tex::render(latex, display, size).ok().map(Arc::new);
        self.hits.borrow_mut().insert(key, rendered.clone());
        rendered
    }

    fn hscroll(&self, key: u64) -> Rc<HScrollState> {
        let mut scrolls = self.scrolls.borrow_mut();
        if scrolls.len() > 512 {
            scrolls.clear();
        }
        scrolls.entry(key).or_insert_with(|| Rc::new(HScrollState::new())).clone()
    }

    pub(crate) fn set_figure_dir(&self, dir: PathBuf) {
        let mut current = self.figure_dir.borrow_mut();
        if current.as_ref() != Some(&dir) {
            *current = Some(dir);
            self.figures.borrow_mut().clear();
        }
    }

    pub(crate) fn load_figure(&self, url: &str) -> Option<FigureData> {
        let name = url.strip_prefix("figure:")?;
        let dir = self.figure_dir.borrow().clone()?;
        let key = format!("{}::{name}", dir.display());
        if let Some(hit) = self.figures.borrow().get(&key) {
            return hit.clone();
        }
        let loaded = crate::svg::figure_path(&dir, name).and_then(|path| {
            let bytes = std::fs::read(path).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let (w, h) = crate::svg::svg_size(&text).unwrap_or((640.0, 400.0));
            Some(FigureData { bytes: Arc::from(bytes), width: w, height: h })
        });
        self.figures.borrow_mut().insert(key, loaded.clone());
        loaded
    }
}

fn figure_element(fig: FigureData, alt: &str, theme: &Theme) -> AnyElement {
    let max_width = spx(760.).as_f32();
    let scale = (max_width / fig.width.max(1.0)).min(1.0);
    let w = gpui::px(fig.width * scale);
    let h = gpui::px(fig.height * scale);
    div()
        .w_full()
        .my(spx(6.))
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(gpui::svg().data(&fig.bytes).w(w).h(h).text_color(theme.ink))
        .when(!alt.trim().is_empty(), |d| {
            d.child(div().text_size(tpx(12.)).line_height(tpx(16.)).text_color(theme.ink_faint).child(alt.trim().to_string()))
        })
        .into_any_element()
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn mix(a: u64, b: u64) -> u64 {
    let mut h = a ^ b.wrapping_mul(0x9e3779b97f4a7c15);
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58476d1ce4e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d049bb133111eb);
    h ^ (h >> 31)
}

/// Render markdown into a list of block elements.
pub fn render(markdown: &str, theme: &Theme, math: &MathCache, cx: &mut App) -> Vec<AnyElement> {
    let blocks = crate::markdown::parse(markdown);
    let seed = hash_bytes(markdown.as_bytes());
    let mut doc = DocBuild::new(seed, math);
    let mut counter = 0u64;
    let mut out = Vec::new();
    for block in &blocks {
        out.push(render_block(block, theme, math, cx, false, seed, &mut counter, &mut doc));
    }
    doc.finish();
    out
}

fn render_block(block: &Block, theme: &Theme, math: &MathCache, cx: &mut App, in_list: bool, seed: u64, counter: &mut u64, doc: &mut DocBuild) -> AnyElement {
    let key = mix(seed, *counter);
    *counter = counter.wrapping_add(1);
    let el = match block {
        Block::Paragraph(inlines) => {
            let el = paragraph(inlines, theme, math, cx, 15., in_list, doc).into_any_element();
            doc.text.push('\n');
            el
        }
        Block::Heading(level, inlines) => {
            let size = match level {
                1 => 24.,
                2 => 20.,
                3 => 17.,
                _ => 15.,
            };
            let el = div()
                .mt(spx(8.))
                .mb(spx(6.))
                .flex()
                .flex_wrap()
                .items_center()
                .text_size(tpx(size))
                .line_height(tpx(size * 1.3))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink)
                .children(atomize(inlines, size, theme, math, cx, true, doc))
                .into_any_element();
            doc.text.push('\n');
            el
        }
        Block::Code { lang, text } => {
            if lang.trim().eq_ignore_ascii_case("svg") {
                doc.text.push_str("[SVG diagram]\n");
                match crate::svg::validate_svg(text) {
                    Ok((svg, w, h)) => figure_element(
                        FigureData { bytes: Arc::from(svg.into_bytes()), width: w, height: h },
                        "",
                        theme,
                    ),
                    Err(_) => code_block_element(lang, text, theme, doc),
                }
            } else {
                code_block_element(lang, text, theme, doc)
            }
        }
        Block::List { ordered, start, items } => {
            let mut rows: Vec<AnyElement> = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let marker = if *ordered { format!("{}.", start + i as u64) } else { "•".to_string() };
                doc.text.push_str(&marker);
                doc.text.push(' ');
                rows.push(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .my(spx(2.))
                        .child(div().flex_shrink_0().w(spx(22.)).text_color(theme.ink_dim).child(marker))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .children(item.iter().map(|b| render_block(b, theme, math, cx, true, seed, counter, doc))),
                        )
                        .into_any_element(),
                );
            }
            div().flex().flex_col().my(spx(4.)).children(rows).into_any_element()
        }
        Block::Quote(blocks) => div()
            .my(spx(6.))
            .pl_3()
            .border_l_2()
            .border_color(theme.line2)
            .text_color(theme.ink_dim)
            .flex()
            .flex_col()
            .children(blocks.iter().map(|b| render_block(b, theme, math, cx, false, seed, counter, doc)))
            .into_any_element(),
        Block::Math(latex) => {
            doc.text.push('$');
            doc.text.push_str(latex);
            doc.text.push('$');
            math_block(latex, key, theme, math, cx)
        }
        Block::Rule => div().my(spx(12.)).w_full().h(spx(1.)).bg(theme.line).into_any_element(),
        Block::Table { align, rows } => table_block(rows, align, key, theme, math, cx, doc),
    };
    if !matches!(block, Block::Math(_) | Block::Rule | Block::Table { .. }) {
        doc.text.push('\n');
    } else if matches!(block, Block::Math(_) | Block::Rule) {
        doc.text.push('\n');
    }
    el
}

fn code_block_element(lang: &str, text: &str, theme: &Theme, doc: &mut DocBuild) -> AnyElement {
    let mut state = super::highlight::HlState::default();
    let lines: Vec<gpui::AnyElement> = text
        .lines()
        .map(|line| {
            let tokens = super::highlight::highlight(line, lang, &mut state);
            let children: Vec<AnyElement> = tokens
                .into_iter()
                .map(|(text, kind)| {
                    let color = match kind {
                        super::highlight::Tok::Keyword => theme.code_kw,
                        super::highlight::Tok::String => theme.code_str,
                        super::highlight::Tok::Number => theme.code_num,
                        super::highlight::Tok::Comment => theme.code_com,
                        super::highlight::Tok::Type => theme.code_type,
                        super::highlight::Tok::Func | super::highlight::Tok::Const => theme.code_fn,
                        _ => theme.ink,
                    };
                    let range = doc.push_span(&text);
                    selectable_span(
                        text,
                        range,
                        div().text_color(color).flex_shrink_0().whitespace_nowrap(),
                        doc.id,
                        doc.selection.clone(),
                        theme,
                        None,
                    )
                })
                .collect();
            doc.text.push('\n');
            div()
                .w_full()
                .whitespace_nowrap()
                .flex()
                .flex_row()
                .items_start()
                .children(children)
                .into_any_element()
        })
        .collect();
    div()
        .my(spx(8.))
        .p_3()
        .rounded(Theme::radius_sm())
        .bg(theme.code_bg)
        .border_1()
        .border_color(theme.line)
        .font_family(MONO)
        .text_size(tpx(13.))
        .line_height(tpx(20.))
        .text_color(theme.ink)
        .flex()
        .flex_col()
        .overflow_hidden()
        .children(lines)
        .into_any_element()
}

fn math_block(latex: &str, key: u64, theme: &Theme, math: &MathCache, cx: &mut App) -> AnyElement {
    let content = match formula(latex, true, 17., theme, math, cx) {
        Some(svg) => div().flex_shrink_0().child(svg).into_any_element(),
        None => div()
            .flex_shrink_0()
            .font_family(MONO)
            .text_size(tpx(13.))
            .text_color(theme.ink_dim)
            .child(latex.to_string())
            .into_any_element(),
    };
    let inner = div()
        .min_w(relative(1.0))
        .flex()
        .flex_shrink_0()
        .justify_center()
        .child(content)
        .into_any_element();
    h_scroll(inner, key, theme, math)
}

fn table_block(rows: &[Vec<Vec<Inline>>], align: &[Alignment], key: u64, theme: &Theme, math: &MathCache, cx: &mut App, doc: &mut DocBuild) -> AnyElement {
    if rows.is_empty() {
        return div().into_any_element();
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0).max(align.len());
    if cols == 0 {
        return div().into_any_element();
    }
    let mut widths = vec![spx(56.); cols];
    for row in rows {
        for (c, cell) in row.iter().enumerate() {
            let need = inline_width(cell, 13.5, math) + spx(22.);
            if need > widths[c] {
                widths[c] = need;
            }
        }
    }
    for w in &mut widths {
        *w = (*w).clamp(spx(56.), spx(460.));
    }
    let total_w: Pixels = widths.iter().fold(spx(0.), |a, b| a + *b);
    let mut table = div()
        .w(total_w)
        .flex()
        .flex_shrink_0()
        .flex_col()
        .rounded(Theme::radius_sm())
        .border_1()
        .border_color(theme.line)
        .overflow_hidden()
        .bg(theme.card);
    for (r, row) in rows.iter().enumerate() {
        let mut cells: Vec<AnyElement> = Vec::with_capacity(cols);
        for c in 0..cols {
            let empty: Vec<Inline> = Vec::new();
            let cell = row.get(c).unwrap_or(&empty);
            let is_header = r == 0;
            let mut inner = div().flex().flex_wrap().items_center().w_full();
            inner = match align.get(c).copied().unwrap_or(Alignment::None) {
                Alignment::Center => inner.justify_center(),
                Alignment::Right => inner.justify_end(),
                _ => inner,
            };
            cells.push(
                div()
                    .w(widths[c])
                    .flex_shrink_0()
                    .px_2()
                    .py(spx(7.))
                    .border_color(theme.line)
                    .when(c + 1 < cols, |d| d.border_r_1())
                    .when(r + 1 < rows.len(), |d| d.border_b_1())
                    .text_size(tpx(13.5))
                    .line_height(tpx(20.))
                    .text_color(theme.ink)
                    .font_weight(if is_header { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL })
                    .child(inner.children(atomize(cell, 13.5, theme, math, cx, false, doc)))
                    .into_any_element(),
            );
            doc.text.push_str(" | ");
        }
        doc.text.push('\n');
        table = table.child(
            div()
                .flex()
                .flex_row()
                .when(r == 0, |d| d.bg(theme.paper2))
                .children(cells),
        );
    }
    h_scroll(table.into_any_element(), key, theme, math)
}

fn inline_width(inlines: &[Inline], size: f32, math: &MathCache) -> Pixels {
    let scaled = size * font_factor();
    let mut w = 0.0f32;
    for inline in inlines {
        match inline.kind {
            InlineKind::Math => {
                if let Some(f) = math.get(&inline.text, false, scaled) {
                    w += f.width + 8.;
                } else {
                    w += inline.text.chars().count() as f32 * scaled * 0.6 + 12.;
                }
            }
            InlineKind::Code => {
                w += inline.text.chars().count() as f32 * ((size - 1.5).max(8.) * font_factor()) * 0.62 + 14.;
            }
            InlineKind::Text => {
                for ch in inline.text.chars() {
                    w += if ch.is_ascii() { scaled * 0.56 } else { scaled * 0.58 };
                }
            }
            InlineKind::Image => {
                w += 240.0;
            }
        }
    }
    gpui::px(w)
}

fn h_scroll(content: AnyElement, key: u64, theme: &Theme, math: &MathCache) -> AnyElement {
    let state = math.hscroll(key);
    let handle = state.handle.clone();
    div()
        .mt(spx(8.))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .id(gpui::ElementId::Name(format!("hscroll-{key}").into()))
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&handle)
                .flex()
                .items_start()
                .child(content),
        )
        .child(h_scrollbar(state, theme))
        .into_any_element()
}

fn h_scrollbar(state: Rc<HScrollState>, theme: &Theme) -> AnyElement {
    let theme = theme.clone();
    canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let _ = cx;
            let max_scroll = state.handle.max_offset().x;
            let viewport = bounds.size.width;
            if max_scroll <= spx(0.5) || viewport <= spx(0.) {
                return;
            }
            let content_w = viewport + max_scroll;
            let thumb_w = (viewport * (viewport / content_w)).max(spx(24.)).min(viewport);
            let track_w = (viewport - thumb_w).max(spx(0.));
            let current = (-state.handle.offset().x).clamp(spx(0.), max_scroll);
            let frac = if max_scroll > spx(0.) { current / max_scroll } else { 0. };
            let track_h = spx(4.);
            let track_y = bounds.origin.y + (bounds.size.height - track_h) / 2.;
            let track = Bounds::new(point(bounds.origin.x, track_y), size(viewport, track_h));
            window.paint_quad(gpui::fill(track, theme.line2.opacity(0.65)).corner_radii(spx(2.)));
            let thumb_h = spx(6.);
            let thumb_x = bounds.origin.x + track_w * frac;
            let thumb = Bounds::new(point(thumb_x, bounds.origin.y + (bounds.size.height - thumb_h) / 2.), size(thumb_w, thumb_h));
            window.paint_quad(gpui::fill(thumb, theme.ink_dim.opacity(0.75)).corner_radii(spx(3.)));

            window.on_mouse_event({
                let state = state.clone();
                let hitbox = hitbox.clone();
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
                        return;
                    }
                    let max_scroll = state.handle.max_offset().x;
                    if max_scroll <= spx(0.5) {
                        return;
                    }
                    let current = (-state.handle.offset().x).clamp(spx(0.), max_scroll);
                    let thumb_x = bounds.origin.x + track_w * (current / max_scroll);
                    let on_thumb = event.position.x >= thumb_x - spx(4.) && event.position.x <= thumb_x + thumb_w + spx(4.);
                    let scroll = if on_thumb {
                        current
                    } else if track_w > spx(0.) {
                        let target = ((event.position.x - bounds.origin.x - thumb_w / 2.) / track_w).clamp(0., 1.);
                        target * max_scroll
                    } else {
                        spx(0.)
                    };
                    state.dragging.set(true);
                    state.drag_start_x.set(event.position.x);
                    state.drag_start_scroll.set(scroll);
                    state.handle.set_offset(point(-scroll, state.handle.offset().y));
                    cx.refresh_windows();
                }
            });
            window.on_mouse_event({
                let state = state.clone();
                move |event: &MouseMoveEvent, _phase, _window, cx| {
                    if !state.dragging.get() {
                        return;
                    }
                    let max_scroll = state.handle.max_offset().x;
                    let dx = event.position.x - state.drag_start_x.get();
                    let target = (state.drag_start_scroll.get() + dx).clamp(spx(0.), max_scroll);
                    state.handle.set_offset(point(-target, state.handle.offset().y));
                    cx.refresh_windows();
                }
            });
            window.on_mouse_event({
                let state = state.clone();
                move |_event: &MouseUpEvent, _phase, _window, cx| {
                    if state.dragging.replace(false) {
                        cx.refresh_windows();
                    }
                }
            });
        },
    )
    .w_full()
    .h(spx(10.))
    .into_any_element()
}

fn paragraph(inlines: &[Inline], theme: &Theme, math: &MathCache, cx: &mut App, size: f32, in_list: bool, doc: &mut DocBuild) -> gpui::Div {
    div()
        .my(spx(if in_list { 0. } else { 6. }))
        .flex()
        .flex_wrap()
        .items_center()
        .text_size(tpx(size))
        .line_height(tpx(size * 1.55))
        .text_color(theme.ink)
        .children(atomize(inlines, size, theme, math, cx, false, doc))
}

/// Atoms of a run of inlines. Punctuation that directly follows a formula (`$u$?`) is glued to
/// the formula so a line never starts with a lone `?`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn atomize(inlines: &[Inline], size: f32, theme: &Theme, math: &MathCache, cx: &mut App, heading: bool, doc: &mut DocBuild) -> Vec<AnyElement> {
    const PUNCT: &str = ".,!?;:)]}";
    let mut out = Vec::new();
    let mut i = 0;
    while i < inlines.len() {
        let inline = &inlines[i];
        let next = inlines.get(i + 1).filter(|n| n.kind == InlineKind::Text && inline.kind == InlineKind::Math);
        let punct_len = next.map_or(0, |n| n.text.chars().take_while(|c| PUNCT.contains(*c)).map(char::len_utf8).sum::<usize>());
        let mut produced = atoms(inline, size, theme, math, cx, heading, doc);
        let next = next.filter(|_| punct_len > 0);
        if let (Some(next), Some(first), Some(f)) = (next, produced.first_mut(), math.get(&inline.text, false, size)) {
            let punct = &next.text[..punct_len];
            doc.text.push_str(punct);
            *first = div()
                .flex()
                .items_center()
                .child(gpui::svg().data(&f.svg).w(spx(f.width)).h(spx(f.height)).text_color(theme.ink))
                .child(punct.to_string())
                .into_any_element();
        }
        out.extend(produced);
        if let Some(next) = next {
            let rest = &next.text[punct_len..];
            if !rest.is_empty() {
                let mut tail = next.clone();
                tail.text = rest.to_string();
                out.extend(atoms(&tail, size, theme, math, cx, heading, doc));
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

/// Split an inline into laid-out atoms: words (keeping trailing spaces), code chips and formulas.
pub(crate) fn atoms(inline: &Inline, size: f32, theme: &Theme, math: &MathCache, cx: &mut App, heading: bool, doc: &mut DocBuild) -> Vec<AnyElement> {
    let mut out = Vec::new();
    match inline.kind {
        InlineKind::Math => {
            doc.text.push('$');
            doc.text.push_str(&inline.text);
            doc.text.push('$');
            if let Some(f) = formula(&inline.text, false, size, theme, math, cx) {
                out.push(div().mx(spx(3.)).child(f).into_any_element());
            } else {
                let range = doc.push_span(&inline.text);
                out.push(selectable_span(
                    inline.text.clone(),
                    range,
                    code_chip_base(theme, size),
                    doc.id,
                    doc.selection.clone(),
                    theme,
                    None,
                ));
            }
        }
        InlineKind::Code => {
            let range = doc.push_span(&inline.text);
            out.push(selectable_span(
                inline.text.clone(),
                range,
                code_chip_base(theme, size),
                doc.id,
                doc.selection.clone(),
                theme,
                None,
            ));
        }
        InlineKind::Image => {
            let url = inline.link.clone().unwrap_or_default();
            doc.text.push_str(&format!("![{}]({})", inline.text, url));
            match math.load_figure(&url) {
                Some(fig) => out.push(figure_element(fig, &inline.text, theme)),
                None => out.push(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(spx(5.))
                        .border_1()
                        .border_color(theme.line2)
                        .text_size(tpx(12.))
                        .text_color(theme.ink_faint)
                        .child(format!("[рисунок: {}]", if inline.text.trim().is_empty() { "figure" } else { inline.text.as_str() }))
                        .into_any_element(),
                ),
            }
        }
        InlineKind::Text => {
            for word in inline.text.split_inclusive(' ') {
                if word.is_empty() {
                    continue;
                }
                let mut el = div();
                if inline.bold {
                    el = el.font_weight(gpui::FontWeight::SEMIBOLD);
                }
                if inline.italic {
                    el = el.italic();
                }
                if inline.strike {
                    el = el.line_through();
                }
                if inline.link.is_some() {
                    el = el.underline();
                }
                let text_color = if heading { theme.ink } else { theme.ink };
                el = el.text_color(text_color);
                let range = doc.push_span(word);
                out.push(selectable_span(
                    word.to_string(),
                    range,
                    el,
                    doc.id,
                    doc.selection.clone(),
                    theme,
                    inline.link.clone(),
                ));
            }
        }
    }
    out
}

fn code_chip_base(theme: &Theme, size: f32) -> gpui::Div {
    div()
        .px(spx(5.))
        .py(spx(1.))
        .mx(spx(1.))
        .rounded(spx(5.))
        .bg(theme.code_bg)
        .border_1()
        .border_color(theme.line)
        .font_family(MONO)
        .text_size(tpx(size - 1.5))
        .text_color(theme.ink)
}

fn formula(latex: &str, display: bool, size: f32, theme: &Theme, math: &MathCache, _cx: &mut App) -> Option<gpui::Svg> {
    // Rendered at the scaled font size, so the SVG's intrinsic size is already correct.
    let f = math.get(latex, display, size * font_factor())?;
    Some(gpui::svg().data(&f.svg).w(gpui::px(f.width)).h(gpui::px(f.height)).text_color(theme.ink))
}

/// Render the question text of a card (same pipeline, slightly larger text).
pub fn render_text(text: &str, size: f32, theme: &Theme, math: &MathCache, cx: &mut App) -> Vec<AnyElement> {
    let blocks = crate::markdown::parse(text);
    let seed = hash_bytes(text.as_bytes());
    let mut doc = DocBuild::new(seed, math);
    let mut counter = 0u64;
    let mut out = Vec::new();
    for block in &blocks {
        match block {
            Block::Paragraph(inlines) => out.push(paragraph(inlines, theme, math, cx, size, false, &mut doc).into_any_element()),
            other => out.push(render_block(other, theme, math, cx, false, seed, &mut counter, &mut doc)),
        }
    }
    doc.finish();
    if out.is_empty() {
        out.push(div().into_any_element());
    }
    let _ = TextAlign::Left;
    out
}

/// Render short inline markdown (labels, options, plan nodes) with selectable text.
pub(crate) fn render_inline_text(text: &str, size: f32, theme: &Theme, math: &MathCache, cx: &mut App) -> Vec<AnyElement> {
    let blocks = crate::markdown::parse(text);
    let seed = hash_bytes(text.as_bytes());
    let mut doc = DocBuild::new_plain(seed);
    let mut out = Vec::new();
    for block in &blocks {
        match block {
            Block::Paragraph(inlines) => out.extend(atomize(inlines, size, theme, math, cx, false, &mut doc)),
            Block::Math(latex) => {
                let inlines = [Inline {
                    kind: InlineKind::Math,
                    text: latex.clone(),
                    bold: false,
                    italic: false,
                    strike: false,
                    link: None,
                }];
                out.extend(atomize(&inlines, size, theme, math, cx, false, &mut doc));
            }
            _ => {}
        }
    }
    doc.finish();
    if out.is_empty() {
        out.push(div().child(text.to_string()).into_any_element());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled, TestAppContext, Window};

    struct Harness {
        math: Arc<MathCache>,
        md: String,
        width: Pixels,
    }

    impl Render for Harness {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = Theme::light();
            cx.set_global(super::super::ThemeGlobal(theme.clone()));
            div().size_full().child(
                div()
                    .w(self.width)
                    .flex()
                    .flex_col()
                    .children(render(&self.md, &theme, &self.math, cx)),
            )
        }
    }

    #[gpui::test]
    fn dragging_markdown_text_selects_and_copies_it(cx: &mut TestAppContext) {
        let md = "Hello world";
        let math = Arc::new(MathCache::default());
        let (_view, cx) = cx.add_window_view(|_, _| Harness { math: math.clone(), md: md.into(), width: gpui::px(400.) });
        cx.run_until_parked();
        let doc_id = hash_bytes(md.as_bytes());
        let first = math.selection.bounds(mix(doc_id ^ 0x5e1ec7, 0)).expect("first word bounds");
        let second = math.selection.bounds(mix(doc_id ^ 0x5e1ec7, 6)).expect("second word bounds");
        let start = point(first.origin.x + gpui::px(1.), first.origin.y + first.size.height / 2.);
        let end = point(second.origin.x + second.size.width - gpui::px(1.), second.origin.y + second.size.height / 2.);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let copied = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        assert!(copied.contains("Hello") && copied.contains("world"), "copied: {copied:?}");
    }

    #[gpui::test]
    fn wide_table_and_math_scroll_horizontally(cx: &mut TestAppContext) {
        let md = "| № | Что проверяют | Где там твои «и/е», «о/а» |\n|---|---|---|\n| 9 | Корни | Проверяемые безударные и чередующиеся гласные, очень длинный текст для переноса |\n\n$$\\int_0^1 \\frac{x^2 + \\sqrt{x}}{x + 1} \\, dx = \\frac{\\pi}{4} - \\frac{1}{2}$$\n";
        let math = Arc::new(MathCache::default());
        let _view = cx.add_window_view(|_, _| Harness { math: math.clone(), md: md.into(), width: gpui::px(180.) });
        cx.run_until_parked();
        let scrolls = math.scrolls.borrow();
        let overflowing: Vec<Pixels> = scrolls.values().filter_map(|s| Some(s.handle.max_offset().x)).filter(|x| *x > gpui::px(1.)).collect();
        assert!(overflowing.len() >= 2, "both wide blocks should be scrollable, got {overflowing:?}");
    }
}
