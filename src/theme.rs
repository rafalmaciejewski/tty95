//! Colour schemes.

use ratatui::style::{Color, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub face: Color,
    /// Lit edge of a raised surface.
    pub light: Color,
    /// Shaded edge.
    pub shadow: Color,
    /// Outermost dark edge.
    pub dark: Color,
    pub text: Color,
    pub disabled: Color,
    pub title: Color,
    pub title_text: Color,
    pub idle_title: Color,
    pub idle_title_text: Color,
    pub window: Color,
    pub window_text: Color,
    pub select: Color,
    pub select_text: Color,
    pub desktop: Color,
}

const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const BLACK: Color = rgb(0x000000);
pub const WHITE: Color = rgb(0xffffff);

pub const STANDARD: Theme = Theme {
    face: rgb(0xc0c0c0),
    light: WHITE,
    shadow: rgb(0x808080),
    dark: BLACK,
    text: BLACK,
    disabled: rgb(0x808080),
    title: rgb(0x000080),
    title_text: WHITE,
    idle_title: rgb(0x808080),
    idle_title_text: rgb(0xc0c0c0),
    window: WHITE,
    window_text: BLACK,
    select: rgb(0x000080),
    select_text: WHITE,
    desktop: rgb(0x008080),
};

/// Name shown in Display Properties, and the colours.
pub const SCHEMES: &[(&str, Theme)] = &[
    ("Standard", STANDARD),
    (
        "Pine Forest",
        Theme {
            face: rgb(0xb8c4b0),
            light: rgb(0xe8f0e0),
            shadow: rgb(0x6c7c64),
            title: rgb(0x205030),
            idle_title: rgb(0x6c7c64),
            idle_title_text: rgb(0xb8c4b0),
            select: rgb(0x205030),
            desktop: rgb(0x2f5f45),
            ..STANDARD
        },
    ),
    (
        "Terracotta",
        Theme {
            face: rgb(0xd8c0a8),
            light: rgb(0xf8ecdc),
            shadow: rgb(0x907860),
            title: rgb(0x984020),
            idle_title: rgb(0x907860),
            idle_title_text: rgb(0xd8c0a8),
            select: rgb(0x984020),
            desktop: rgb(0x7c5a48),
            ..STANDARD
        },
    ),
    (
        "Overcast",
        Theme {
            face: rgb(0xa8b4c4),
            light: rgb(0xd8e0ec),
            shadow: rgb(0x60708c),
            title: rgb(0x40587c),
            idle_title: rgb(0x60708c),
            idle_title_text: rgb(0xa8b4c4),
            select: rgb(0x40587c),
            desktop: rgb(0x485868),
            ..STANDARD
        },
    ),
    (
        "Night Shift",
        Theme {
            face: rgb(0x303038),
            light: rgb(0x60606c),
            shadow: rgb(0x18181c),
            dark: BLACK,
            text: rgb(0xe8e8e8),
            disabled: rgb(0x808088),
            title: rgb(0x5030a0),
            title_text: WHITE,
            idle_title: rgb(0x484850),
            idle_title_text: rgb(0xa0a0a8),
            window: rgb(0x18181c),
            window_text: rgb(0xe8e8e8),
            select: rgb(0x5030a0),
            select_text: WHITE,
            desktop: rgb(0x101018),
        },
    ),
];

impl Theme {
    pub fn by_name(name: &str) -> Theme {
        SCHEMES.iter().find(|(n, _)| *n == name).map_or(STANDARD, |(_, t)| *t)
    }
    pub fn face(&self) -> Style {
        Style::new().fg(self.text).bg(self.face)
    }
    pub fn field(&self) -> Style {
        Style::new().fg(self.window_text).bg(self.window)
    }
    pub fn selected(&self) -> Style {
        Style::new().fg(self.select_text).bg(self.select)
    }
    pub fn greyed(&self) -> Style {
        Style::new().fg(self.disabled).bg(self.face)
    }
}

pub fn to_rgb(c: Color) -> (u8, u8, u8) {
    match c {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => (0, 0, 0),
    }
}
