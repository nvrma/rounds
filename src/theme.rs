//! Palette: the terminal's own, as in drawer. Every colour is the terminal's
//! default or one of its 16 ANSI slots, so rounds matches any theme and
//! follows it when the theme changes.

use ratatui::style::{Color, Modifier, Style};

use crate::checks::Severity;

/// Primary text: the terminal's foreground.
pub const TEXT: Color = Color::Reset;
/// Secondary text: ANSI white.
pub const SECONDARY: Color = Color::Indexed(7);
/// Selected row: the theme's own selection grey.
pub const ROW_SEL: Color = Color::Indexed(8);
/// Pane borders.
pub const RULE: Color = Color::Indexed(8);
/// The focused pane's top rule, and popups.
pub const FOCUS_RULE: Color = Color::Indexed(4);
/// Only on what can be acted on right now: key hints, the selected name.
pub const LIVE: Color = Color::Indexed(3);
pub const OK: Color = Color::Indexed(2);
pub const ERR: Color = Color::Indexed(1);
pub const WARN: Color = Color::Indexed(3);

pub fn st(c: Color) -> Style {
    Style::new().fg(c)
}

/// Tertiary text: the foreground, dimmed by the terminal.
pub fn faint() -> Style {
    Style::new().fg(TEXT).add_modifier(Modifier::DIM)
}

pub fn meta() -> Style {
    st(SECONDARY).add_modifier(Modifier::ITALIC)
}

pub fn severity(s: Severity) -> Style {
    match s {
        Severity::Critical => st(ERR).add_modifier(Modifier::BOLD),
        Severity::Warning => st(WARN).add_modifier(Modifier::BOLD),
        Severity::Info => faint(),
    }
}

/// The mark in front of a problem. Plain characters: no special font needed.
pub fn glyph(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "✗",
        Severity::Warning => "!",
        Severity::Info => "·",
    }
}

/// One colour per machine, from the theme's accents (red is kept for errors).
const TABS: [Color; 9] = [
    Color::Indexed(4),
    Color::Indexed(5),
    Color::Indexed(6),
    Color::Indexed(2),
    Color::Indexed(12),
    Color::Indexed(13),
    Color::Indexed(14),
    Color::Indexed(10),
    Color::Indexed(11),
];

/// Stable colour for a machine name (FNV-1a, so it never shifts when the
/// list is reordered).
pub fn tab_for(name: &str) -> Color {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    TABS[(h % TABS.len() as u32) as usize]
}

/// Letter-spaced uppercase pane titles.
pub fn tracked(s: &str) -> String {
    let up = s.to_uppercase();
    let mut out = String::with_capacity(up.len() * 2);
    for (i, c) in up.chars().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}
