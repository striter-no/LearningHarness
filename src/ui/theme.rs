//! Visual design: a warm "paper and ink" palette (after vibeprompts.dev) in light and dark.
//! Minimalism, hairline borders, soft radii, Inter for text and JetBrains Mono for code.

use gpui::{Hsla, Pixels, Rgba, rgb};
use super::scale::spx;

pub const FONT: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Page background.
    pub paper: Rgba,
    /// Raised / hover surfaces.
    pub paper2: Rgba,
    /// Cards.
    pub card: Rgba,
    pub line: Rgba,
    pub line2: Rgba,
    /// Primary text.
    pub ink: Rgba,
    pub ink_dim: Rgba,
    pub ink_faint: Rgba,
    /// Accent (buttons, active items).
    pub accent: Rgba,
    pub accent_ink: Rgba,
    pub ok: Rgba,
    pub bad: Rgba,
    pub warn: Rgba,
    /// Code block background.
    pub code_bg: Rgba,
    /// Syntax highlighting (muted, GitHub-like).
    pub code_kw: Rgba,
    pub code_str: Rgba,
    pub code_num: Rgba,
    pub code_com: Rgba,
    pub code_type: Rgba,
    pub code_fn: Rgba,
    /// Text selection.
    pub selection: Rgba,
    pub shadow: Hsla,
}

impl Theme {
    pub fn light() -> Self {
        Self {
            dark: false,
            paper: rgb(0xf5f4f0),
            paper2: rgb(0xefeee9),
            card: rgb(0xffffff),
            line: rgb(0xe4e2dc),
            line2: rgb(0xd8d6cf),
            ink: rgb(0x14140f),
            ink_dim: rgb(0x5f5d55),
            ink_faint: rgb(0x97948b),
            accent: rgb(0x14140f),
            accent_ink: rgb(0xf5f4f0),
            ok: rgb(0x128a4d),
            bad: rgb(0xb42318),
            warn: rgb(0xb7791f),
            code_bg: rgb(0xefeee9),
            code_kw: rgb(0x8250df),
            code_str: rgb(0x0a7c5a),
            code_num: rgb(0xb15a00),
            code_com: rgb(0x97948b),
            code_type: rgb(0x954cae),
            code_fn: rgb(0x1f6feb),
            selection: rgb(0xdcdad2),
            shadow: gpui::hsla(0.0, 0.0, 0.0, 0.12),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            paper: rgb(0x14140f),
            paper2: rgb(0x1d1d18),
            card: rgb(0x20201a),
            line: rgb(0x2c2c25),
            line2: rgb(0x3a3a31),
            ink: rgb(0xf0efe9),
            ink_dim: rgb(0xa8a69b),
            ink_faint: rgb(0x706e64),
            accent: rgb(0xf0efe9),
            accent_ink: rgb(0x14140f),
            ok: rgb(0x4cc38a),
            bad: rgb(0xf0705f),
            warn: rgb(0xe2a93b),
            code_bg: rgb(0x1a1a15),
            code_kw: rgb(0xc297ff),
            code_str: rgb(0x6fda8a),
            code_num: rgb(0xffab70),
            code_com: rgb(0x706e64),
            code_type: rgb(0xd2a8ff),
            code_fn: rgb(0x79c0ff),
            selection: rgb(0x3a3a31),
            shadow: gpui::hsla(0.0, 0.0, 0.0, 0.5),
        }
    }

    pub fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    /// Ink at reduced opacity (for placeholders, disabled text).
    pub fn ink_alpha(&self, alpha: f32) -> Hsla {
        gpui::Hsla::from(self.ink).opacity(alpha)
    }

    pub fn radius() -> Pixels {
        spx(16.)
    }

    pub fn radius_sm() -> Pixels {
        spx(10.)
    }

    pub fn sidebar_width() -> Pixels {
        spx(288.)
    }

    /// Width of the collapsed sidebar (icons only) used in narrow windows.
    pub fn rail_width() -> Pixels {
        spx(56.)
    }

    /// Below this window width the sidebar collapses and two-column layouts stack.
    pub fn compact_width() -> Pixels {
        spx(860.)
    }
}
