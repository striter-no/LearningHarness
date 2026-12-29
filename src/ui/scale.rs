//! Interface and font scaling.
//!
//! The factors live in atomics so every `tpx`/`spx` call reads the current value without
//! needing an `App` context (rendering is single-threaded). `tpx` scales text sizes and
//! line heights; `spx` scales paddings, gaps and control dimensions.

use std::sync::atomic::{AtomicU32, Ordering};

static UI: AtomicU32 = AtomicU32::new(f32::to_bits(1.0));
static FONT: AtomicU32 = AtomicU32::new(f32::to_bits(1.0));

/// Apply new factors (clamped to a sane range).
pub fn set_scale(ui: f32, font: f32) {
    let clamp = |v: f32| v.clamp(0.7, 1.6);
    UI.store(f32::to_bits(clamp(ui)), Ordering::Relaxed);
    FONT.store(f32::to_bits(clamp(font)), Ordering::Relaxed);
}

pub fn ui_factor() -> f32 {
    f32::from_bits(UI.load(Ordering::Relaxed))
}

pub fn font_factor() -> f32 {
    f32::from_bits(FONT.load(Ordering::Relaxed))
}

/// Scaled text size / line height.
pub fn tpx(base: f32) -> gpui::Pixels {
    gpui::px(base * font_factor())
}

/// Scaled spacing / control dimension.
pub fn spx(base: f32) -> gpui::Pixels {
    gpui::px(base * ui_factor())
}
