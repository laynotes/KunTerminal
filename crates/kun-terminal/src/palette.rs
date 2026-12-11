use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl TerminalRgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub const fn dimmed(self) -> Self {
        Self {
            r: (self.r as u16 * 2 / 3) as u8,
            g: (self.g as u16 * 2 / 3) as u8,
            b: (self.b as u16 * 2 / 3) as u8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalPalette {
    pub background: TerminalRgb,
    pub foreground: TerminalRgb,
    pub cursor: TerminalRgb,
    pub selection_bg: TerminalRgb,
    pub ansi: [TerminalRgb; 16],
}

impl TerminalPalette {
    /// Exact dark terminal palette from legacy KunTerminal `App.tsx`.
    pub const fn kun_dark() -> Self {
        Self {
            background: TerminalRgb::new(0x0f, 0x17, 0x2a),
            foreground: TerminalRgb::new(0xf8, 0xfa, 0xfc),
            cursor: TerminalRgb::new(0xf8, 0xfa, 0xfc),
            selection_bg: TerminalRgb::new(0x27, 0x32, 0x44),
            ansi: [
                TerminalRgb::new(0x00, 0x00, 0x00), // black
                TerminalRgb::new(0xfb, 0x71, 0x85), // red
                TerminalRgb::new(0x22, 0xc5, 0x5e), // green
                TerminalRgb::new(0xfb, 0xbf, 0x24), // yellow
                TerminalRgb::new(0x31, 0x68, 0xf4), // blue
                TerminalRgb::new(0xfb, 0x71, 0x85), // magenta
                TerminalRgb::new(0x38, 0xbd, 0xf8), // cyan
                TerminalRgb::new(0xf8, 0xfa, 0xfc), // white
                TerminalRgb::new(0x8b, 0x96, 0xa8), // brightBlack
                TerminalRgb::new(0xfb, 0x8f, 0xa0), // brightRed
                TerminalRgb::new(0x4a, 0xde, 0x80), // brightGreen
                TerminalRgb::new(0xfa, 0xcc, 0x15), // brightYellow
                TerminalRgb::new(0x4f, 0x7c, 0xff), // brightBlue
                TerminalRgb::new(0xfd, 0xa4, 0xaf), // brightMagenta
                TerminalRgb::new(0x67, 0xe8, 0xf9), // brightCyan
                TerminalRgb::new(0xff, 0xff, 0xff), // brightWhite
            ],
        }
    }

    /// Exact light terminal palette from legacy KunTerminal `App.tsx`.
    pub const fn kun_light() -> Self {
        Self {
            background: TerminalRgb::new(0xff, 0xff, 0xff),
            foreground: TerminalRgb::new(0x1f, 0x29, 0x37),
            cursor: TerminalRgb::new(0x1f, 0x29, 0x37),
            selection_bg: TerminalRgb::new(0xdb, 0xea, 0xfe),
            ansi: [
                TerminalRgb::new(0x11, 0x18, 0x27), // black
                TerminalRgb::new(0xdc, 0x26, 0x26), // red
                TerminalRgb::new(0x05, 0x96, 0x69), // green
                TerminalRgb::new(0xd9, 0x77, 0x06), // yellow
                TerminalRgb::new(0x1e, 0x40, 0xaf), // blue
                TerminalRgb::new(0xbe, 0x18, 0x5d), // magenta
                TerminalRgb::new(0x08, 0x91, 0xb2), // cyan
                TerminalRgb::new(0x37, 0x41, 0x51), // white
                TerminalRgb::new(0x4b, 0x55, 0x63), // brightBlack
                TerminalRgb::new(0xdc, 0x26, 0x26), // brightRed
                TerminalRgb::new(0x05, 0x96, 0x69), // brightGreen
                TerminalRgb::new(0xd9, 0x77, 0x06), // brightYellow
                TerminalRgb::new(0x1e, 0x40, 0xaf), // brightBlue
                TerminalRgb::new(0xbe, 0x18, 0x5d), // brightMagenta
                TerminalRgb::new(0x08, 0x91, 0xb2), // brightCyan
                TerminalRgb::new(0x11, 0x18, 0x27), // brightWhite
            ],
        }
    }
}

pub fn indexed_color(index: u8, palette: &TerminalPalette, term_colors: &Colors) -> TerminalRgb {
    let idx = index as usize;
    if let Some(rgb) = term_colors[idx] {
        return TerminalRgb::new(rgb.r, rgb.g, rgb.b);
    }
    if idx < 16 {
        return palette.ansi[idx];
    }
    if idx < 232 {
        let cube = idx - 16;
        let r = cube / 36;
        let g = (cube / 6) % 6;
        let b = cube % 6;
        let scale = |v: usize| -> u8 {
            if v == 0 {
                0
            } else {
                (55 + v * 40) as u8
            }
        };
        return TerminalRgb::new(scale(r), scale(g), scale(b));
    }
    let level = (8 + (idx - 232) * 10) as u8;
    TerminalRgb::new(level, level, level)
}

pub fn resolve_color(
    color: Color,
    is_fg: bool,
    flags: Flags,
    palette: &TerminalPalette,
    term_colors: &Colors,
) -> TerminalRgb {
    match color {
        Color::Spec(rgb) => TerminalRgb::new(rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => {
            let mut idx = index;
            if is_fg && flags.contains(Flags::BOLD) && idx < 8 {
                idx += 8;
            }
            let base = indexed_color(idx, palette, term_colors);
            if is_fg && flags.contains(Flags::DIM) {
                base.dimmed()
            } else {
                base
            }
        }
        Color::Named(named) => {
            let idx = named as usize;
            if let Some(rgb) = term_colors[idx] {
                return TerminalRgb::new(rgb.r, rgb.g, rgb.b);
            }
            match idx {
                0..=7 => {
                    let color_idx = if is_fg && flags.contains(Flags::BOLD) {
                        idx + 8
                    } else {
                        idx
                    };
                    let base = palette.ansi[color_idx];
                    if is_fg && flags.contains(Flags::DIM) {
                        base.dimmed()
                    } else {
                        base
                    }
                }
                8..=15 => {
                    let base = palette.ansi[idx];
                    if is_fg && flags.contains(Flags::DIM) {
                        base.dimmed()
                    } else {
                        base
                    }
                }
                256 | 267 => {
                    if is_fg && flags.contains(Flags::DIM) {
                        palette.foreground.dimmed()
                    } else {
                        palette.foreground
                    }
                }
                257 => palette.background,
                258 => palette.cursor,
                259..=266 => palette.ansi[idx - 259].dimmed(),
                268 => palette.foreground.dimmed(),
                _ => {
                    if is_fg {
                        palette.foreground
                    } else {
                        palette.background
                    }
                }
            }
        }
    }
}
