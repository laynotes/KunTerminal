use std::sync::{Arc, Mutex};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{Config, TermMode, point_to_viewport, viewport_to_point};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor};

use crate::palette::{TerminalPalette, TerminalRgb, resolve_color};

pub type TerminalMatch = Match;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalCursorShape {
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCursor {
    pub col: usize,
    pub row: usize,
    pub visible: bool,
    pub shape: TerminalCursorShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotCell {
    pub c: char,
    pub fg: TerminalRgb,
    pub bg: TerminalRgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub wide: bool,
    pub wide_spacer: bool,
    pub wrapline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFileLink {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub display_offset: usize,
    pub history_size: usize,
    pub cursor: TerminalCursor,
    pub mode_app_cursor: bool,
    pub mode_bracketed_paste: bool,
    pub mode_alt_screen: bool,
    pub title: Option<String>,
    pub cells: Vec<SnapshotCell>,
}

pub trait TerminalEngine: Send {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: usize, rows: usize);
    fn cols(&self) -> usize;
    fn rows(&self) -> usize;
    fn scroll_display(&mut self, delta: i32);
    fn reset_scroll(&mut self);
    fn clear_history(&mut self);
    fn snapshot(&self, palette: &TerminalPalette) -> TerminalSnapshot;
    fn take_pty_responses(&mut self) -> Vec<Vec<u8>>;
    fn text_in_selection(&self, start: (usize, usize), end: (usize, usize)) -> String;
}

#[derive(Default)]
struct SharedEventState {
    title: Option<String>,
    pty_responses: Vec<Vec<u8>>,
    bell_pending: bool,
}

#[derive(Clone)]
struct EventProxy {
    shared: Arc<Mutex<SharedEventState>>,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let Ok(mut state) = self.shared.lock() else {
            return;
        };
        match event {
            Event::Title(title) => {
                state.title = Some(title);
            }
            Event::ResetTitle => {
                state.title = None;
            }
            Event::PtyWrite(text) => {
                if !text.is_empty() {
                    state.pty_responses.push(text.into_bytes());
                }
            }
            Event::Bell => {
                state.bell_pending = true;
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct TermDimensions {
    cols: usize,
    rows: usize,
}

impl Dimensions for TermDimensions {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct AlacrittyEngine {
    term: Term<EventProxy>,
    processor: Processor,
    shared: Arc<Mutex<SharedEventState>>,
    cols: usize,
    rows: usize,
}

impl AlacrittyEngine {
    pub fn is_alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Inclusive grid columns for the non-whitespace token at a viewport cell.
    pub fn word_at(&self, col: usize, row: usize) -> Option<(usize, usize)> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let grid = self.term.grid();
        let point = viewport_to_point(grid.display_offset(), Point::new(row, Column(col)));
        let line = &grid[point.line];
        let in_word = |index| {
            let cell = &line[Column(index)];
            cell.flags.contains(Flags::WIDE_CHAR_SPACER) || !cell.c.is_whitespace()
        };
        if !in_word(col) {
            return None;
        }
        let (mut start, mut end) = (col, col);
        while start > 0 && in_word(start - 1) {
            start -= 1;
        }
        while end + 1 < self.cols && in_word(end + 1) {
            end += 1;
        }
        Some((start, end))
    }

    pub fn scroll_position(&self) -> (usize, usize) {
        let grid = self.term.grid();
        (grid.display_offset(), grid.history_size())
    }

    /// Extract the most recent lines from scrollback + visible viewport,
    /// bounded by both `max_lines` and `max_bytes`.
    pub fn recent_text(&self, max_lines: usize, max_bytes: usize) -> String {
        if self.cols == 0 || self.rows == 0 || max_lines == 0 || max_bytes == 0 {
            return String::new();
        }
        let grid = self.term.grid();
        let history = grid.history_size();
        let total_available = history + self.rows;
        let take = max_lines.min(total_available);
        // Alacritty Grid indexes visible screen as Line(0)..Line(rows-1) and
        // scrollback as Line(-1)..Line(-(history as i32)).
        let end_line = (self.rows as i32) - 1;
        let start_line = end_line - (take as i32) + 1;
        let start_pt = Point::new(Line(start_line), Column(0));
        let end_pt = Point::new(Line(end_line), Column(self.cols - 1));
        let text = self.term.bounds_to_string(start_pt, end_pt);
        let trimmed = text.trim_end();
        if trimmed.len() <= max_bytes {
            return trimmed.to_owned();
        }
        let mut start = trimmed.len().saturating_sub(max_bytes);
        while start < trimmed.len() && !trimmed.is_char_boundary(start) {
            start += 1;
        }
        trimmed[start..].to_owned()
    }

    pub fn search_text(&self, text: &str) -> Vec<TerminalMatch> {
        if text.is_empty() {
            return Vec::new();
        }
        let mut literal = String::new();
        for c in text.chars() {
            if "\\.+*?()|[]{}^$".contains(c) {
                literal.push('\\');
            }
            literal.push(c);
        }
        let Ok(mut regex) = RegexSearch::new(&literal) else {
            return Vec::new();
        };
        let from = Point::new(self.term.topmost_line(), Column(0));
        let to = Point::new(self.term.bottommost_line(), Column(self.cols - 1));
        RegexIter::new(from, to, Direction::Right, &self.term, &mut regex).collect()
    }

    pub fn link_at(&self, column: usize, row: usize) -> Option<String> {
        if column >= self.cols || row >= self.rows {
            return None;
        }
        let grid = self.term.grid();
        let point = viewport_to_point(grid.display_offset(), Point::new(row, Column(column)));
        if let Some(link) = grid[point].hyperlink() {
            return web_link(link.uri()).map(str::to_owned);
        }
        web_link(&self.token_at(column, row)?).map(str::to_owned)
    }

    pub fn file_link_at(&self, column: usize, row: usize) -> Option<TerminalFileLink> {
        if column >= self.cols || row >= self.rows {
            return None;
        }
        let grid = self.term.grid();
        let point = viewport_to_point(grid.display_offset(), Point::new(row, Column(column)));
        if grid[point].hyperlink().is_some() {
            return None;
        }
        parse_file_link(&self.token_at(column, row)?)
    }

    fn token_at(&self, column: usize, row: usize) -> Option<String> {
        if column >= self.cols || row >= self.rows {
            return None;
        }
        let grid = self.term.grid();
        let point = viewport_to_point(grid.display_offset(), Point::new(row, Column(column)));
        let line = &grid[point.line];
        let separator = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`');
        if separator(line[point.column].c) {
            return None;
        }
        let mut start = column;
        while start > 0 && !separator(line[Column(start - 1)].c) {
            start -= 1;
        }
        let mut end = column + 1;
        while end < self.cols && !separator(line[Column(end)].c) {
            end += 1;
        }
        let token = self.term.bounds_to_string(
            Point::new(point.line, Column(start)),
            Point::new(point.line, Column(end - 1)),
        );
        Some(
            token
                .trim_start_matches(['(', '[', '{'])
                .trim_end_matches([')', ']', '}', '.', ',', ';', '!', '?'])
                .to_owned(),
        )
    }

    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let shared = Arc::new(Mutex::new(SharedEventState::default()));
        let proxy = EventProxy {
            shared: Arc::clone(&shared),
        };
        let dims = TermDimensions { cols, rows };
        let config = Config {
            scrolling_history: 10_000,
            ..Config::default()
        };
        let term = Term::new(config, &dims, proxy);
        Self {
            term,
            processor: Processor::new(),
            shared,
            cols,
            rows,
        }
    }

    pub fn configure(
        &mut self,
        scrolling_history: usize,
        cursor_shape: TerminalCursorShape,
        cursor_blinking: bool,
    ) {
        let shape = match cursor_shape {
            TerminalCursorShape::Block => CursorShape::Block,
            TerminalCursorShape::Underline => CursorShape::Underline,
            TerminalCursorShape::Beam => CursorShape::Beam,
            TerminalCursorShape::HollowBlock => CursorShape::HollowBlock,
            TerminalCursorShape::Hidden => CursorShape::Hidden,
        };
        let config = Config {
            scrolling_history: scrolling_history.clamp(500, 100_000),
            default_cursor_style: CursorStyle {
                shape,
                blinking: cursor_blinking,
            },
            ..Config::default()
        };
        self.term.set_options(config);
    }

    pub fn take_bell(&mut self) -> bool {
        let Ok(mut state) = self.shared.lock() else {
            return false;
        };
        std::mem::take(&mut state.bell_pending)
    }
}

fn web_link(text: &str) -> Option<&str> {
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))?;
    (!rest.is_empty() && !text.chars().any(|c| c.is_control() || c.is_whitespace())).then_some(text)
}

fn parse_file_link(token: &str) -> Option<TerminalFileLink> {
    let token = token.trim_end_matches(':');
    let mut rest = token;
    let mut numbers = Vec::new();
    while numbers.len() < 2 {
        let Some((before, number)) = split_trailing_number(rest) else {
            break;
        };
        numbers.push(number);
        rest = before;
    }
    let (path, line, column) = match numbers.as_slice() {
        [line] => (rest, Some(*line), None),
        [column, line] => (rest, Some(*line), Some(*column)),
        [] => (token, None, None),
        _ => return None,
    };
    if !is_path_like(path) {
        return None;
    }
    Some(TerminalFileLink {
        path: path.to_owned(),
        line,
        column,
    })
}

fn split_trailing_number(text: &str) -> Option<(&str, u32)> {
    let (before, digits) = text.rsplit_once(':')?;
    if digits.is_empty() || before.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = digits.parse::<u32>().ok()?;
    (number > 0).then_some((before, number))
}

fn is_path_like(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 4096
        || path.contains("://")
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    if path.starts_with('/')
        || path.starts_with("./")
        || path.starts_with("../")
        || path.starts_with("~/")
        || path.starts_with(".\\")
        || path.starts_with("..\\")
    {
        return true;
    }
    if path.contains('/') || path.contains('\\') {
        return true;
    }
    let Some((stem, extension)) = path.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !extension.is_empty()
        && extension.len() <= 10
        && extension
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

impl TerminalEngine for AlacrittyEngine {
    fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.term.resize(TermDimensions { cols, rows });
    }

    fn cols(&self) -> usize {
        self.cols
    }

    fn rows(&self) -> usize {
        self.rows
    }

    fn scroll_display(&mut self, delta: i32) {
        if delta != 0 {
            self.term.scroll_display(Scroll::Delta(delta));
        }
    }

    fn reset_scroll(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    fn clear_history(&mut self) {
        self.term.grid_mut().clear_history();
        self.term.scroll_display(Scroll::Bottom);
    }

    fn snapshot(&self, palette: &TerminalPalette) -> TerminalSnapshot {
        let content = self.term.renderable_content();
        let display_offset = content.display_offset;
        let term_colors = content.colors;
        let grid = self.term.grid();
        let history_size = grid.total_lines().saturating_sub(grid.screen_lines());

        let blank_cell = SnapshotCell {
            c: ' ',
            fg: palette.foreground,
            bg: palette.background,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            wide: false,
            wide_spacer: false,
            wrapline: false,
        };
        let mut cells = vec![blank_cell; self.rows * self.cols];

        for indexed in content.display_iter {
            let Some(vp) = point_to_viewport(display_offset, indexed.point) else {
                continue;
            };
            if vp.line >= self.rows || vp.column.0 >= self.cols {
                continue;
            }
            let cell = indexed.cell;
            let flags = cell.flags;

            let mut fg = resolve_color(cell.fg, true, flags, palette, term_colors);
            let mut bg = resolve_color(cell.bg, false, flags, palette, term_colors);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }

            let idx = vp.line * self.cols + vp.column.0;
            cells[idx] = SnapshotCell {
                c: cell.c,
                fg,
                bg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strikethrough: flags.contains(Flags::STRIKEOUT),
                wide: flags.contains(Flags::WIDE_CHAR),
                wide_spacer: flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
                wrapline: flags.contains(Flags::WRAPLINE),
            };
        }

        let cursor_vp = point_to_viewport(display_offset, content.cursor.point);
        let cursor_shape = match content.cursor.shape {
            CursorShape::Block => TerminalCursorShape::Block,
            CursorShape::Underline => TerminalCursorShape::Underline,
            CursorShape::Beam => TerminalCursorShape::Beam,
            CursorShape::HollowBlock => TerminalCursorShape::HollowBlock,
            CursorShape::Hidden => TerminalCursorShape::Hidden,
        };
        let cursor = match cursor_vp {
            Some(pt) if pt.line < self.rows && pt.column.0 < self.cols => TerminalCursor {
                col: pt.column.0,
                row: pt.line,
                visible: cursor_shape != TerminalCursorShape::Hidden,
                shape: cursor_shape,
            },
            _ => TerminalCursor {
                col: 0,
                row: 0,
                visible: false,
                shape: TerminalCursorShape::Hidden,
            },
        };

        let title = self
            .shared
            .lock()
            .ok()
            .and_then(|state| state.title.clone());

        TerminalSnapshot {
            cols: self.cols,
            rows: self.rows,
            display_offset,
            history_size,
            cursor,
            mode_app_cursor: content.mode.contains(TermMode::APP_CURSOR),
            mode_bracketed_paste: self.bracketed_paste(),
            mode_alt_screen: self.is_alt_screen(),
            title,
            cells,
        }
    }

    fn take_pty_responses(&mut self) -> Vec<Vec<u8>> {
        let Ok(mut state) = self.shared.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut state.pty_responses)
    }

    fn text_in_selection(&self, start: (usize, usize), end: (usize, usize)) -> String {
        let display_offset = self.term.grid().display_offset();
        let (a_col, a_row) = (start.0.min(self.cols - 1), start.1.min(self.rows - 1));
        let (b_col, b_row) = (end.0.min(self.cols - 1), end.1.min(self.rows - 1));
        let (s, e) = if (a_row, a_col) <= (b_row, b_col) {
            ((a_col, a_row), (b_col, b_row))
        } else {
            ((b_col, b_row), (a_col, a_row))
        };

        let start_pt = viewport_to_point(display_offset, Point::new(s.1, Column(s.0)));
        let end_pt = viewport_to_point(display_offset, Point::new(e.1, Column(e.0)));
        self.term.bounds_to_string(start_pt, end_pt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_mode_tracks_alternate_screen_switches() {
        let mut engine = AlacrittyEngine::new(80, 24);
        assert!(!engine.is_alt_screen());
        engine.feed(b"\x1b[?1049h");
        assert!(engine.is_alt_screen());
        engine.feed(b"\x1b[?1049l");
        assert!(!engine.is_alt_screen());
    }

    #[test]
    fn parses_ansi_colors_and_cjk_wide_cells() {
        let mut engine = AlacrittyEngine::new(20, 5);
        engine.feed(b"\x1b[32mOK\x1b[0m \xe4\xb8\xad\xe6\x96\x87");
        let palette = TerminalPalette::kun_dark();
        let snap = engine.snapshot(&palette);

        assert_eq!(snap.cells[0].c, 'O');
        assert_eq!(snap.cells[0].fg, palette.ansi[2]);
        assert_eq!(snap.cells[1].c, 'K');
        assert_eq!(snap.cells[2].c, ' ');
        assert_eq!(snap.cells[3].c, '中');
        assert!(snap.cells[3].wide);
        assert!(snap.cells[4].wide_spacer);
        assert_eq!(snap.cells[5].c, '文');
        assert!(snap.cells[5].wide);
    }

    #[test]
    fn finds_literal_text_in_history_and_terminal_links() {
        let mut engine = AlacrittyEngine::new(48, 2);
        engine.feed(b"[one] test\r\nplain text\r\n(https://example.com).\r\n\x1b]8;;https://example.com/link\x1b\\link\x1b]8;;\x1b\\");
        let hits = engine.search_text("[one]");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].start().line.0 < 0);
        assert_eq!(engine.link_at(2, 0).as_deref(), Some("https://example.com"));
        assert_eq!(
            engine.link_at(2, 1).as_deref(),
            Some("https://example.com/link")
        );
    }

    #[test]
    fn detects_file_links_with_line_and_column() {
        let mut engine = AlacrittyEngine::new(64, 6);
        engine.feed(
            b"src/main.rs:12:5: error\r\nmain.rs\r\nhttps://example.com/a:12\r\n/tmp/a.rs:3\r\nC:\\src\\b.rs:8:2\r\n",
        );

        assert_eq!(
            engine.file_link_at(2, 0),
            Some(TerminalFileLink {
                path: "src/main.rs".into(),
                line: Some(12),
                column: Some(5),
            })
        );
        assert_eq!(
            engine.file_link_at(0, 1),
            Some(TerminalFileLink {
                path: "main.rs".into(),
                line: None,
                column: None,
            })
        );
        assert_eq!(engine.file_link_at(0, 2), None);
        assert_eq!(engine.link_at(0, 2).as_deref(), Some("https://example.com/a:12"));
        assert_eq!(
            engine.file_link_at(0, 3),
            Some(TerminalFileLink {
                path: "/tmp/a.rs".into(),
                line: Some(3),
                column: None,
            })
        );
        assert_eq!(
            engine.file_link_at(0, 4),
            Some(TerminalFileLink {
                path: "C:\\src\\b.rs".into(),
                line: Some(8),
                column: Some(2),
            })
        );
    }

    #[test]
    fn emits_pty_response_on_dsr_query() {
        let mut engine = AlacrittyEngine::new(80, 24);
        engine.feed(b"abc\x1b[6n");
        let responses = engine.take_pty_responses();
        assert_eq!(responses, vec![b"\x1b[1;4R".to_vec()]);
    }

    #[test]
    fn word_selection_handles_wide_cells_whitespace_and_scrollback() {
        let mut engine = AlacrittyEngine::new(24, 2);
        engine.feed("中文 path/file\r\nnext\r\nlast".as_bytes());
        engine.scroll_display(1);
        assert_eq!(engine.word_at(1, 0), Some((0, 3)));
        assert_eq!(engine.word_at(4, 0), None);
        assert_eq!(engine.word_at(8, 0), Some((5, 13)));
        assert_eq!(engine.text_in_selection((3, 0), (0, 0)), "中文");
        assert_eq!(engine.word_at(24, 0), None);
    }

    #[test]
    fn extracts_selection_text() {
        let mut engine = AlacrittyEngine::new(20, 5);
        engine.feed(b"hello world\r\nsecond line");
        let selected = engine.text_in_selection((0, 0), (4, 0));
        assert_eq!(selected, "hello");
    }

    #[test]
    fn updates_title_and_resizes() {
        let mut engine = AlacrittyEngine::new(40, 10);
        engine.feed(b"\x1b]0;KunShell\x07");
        engine.resize(100, 30);
        let snap = engine.snapshot(&TerminalPalette::kun_dark());
        assert_eq!(snap.cols, 100);
        assert_eq!(snap.rows, 30);
        assert_eq!(snap.title.as_deref(), Some("KunShell"));
    }

    #[test]
    fn configure_updates_cursor_style_and_scrollback_and_take_bell_consumes_once() {
        let mut engine = AlacrittyEngine::new(40, 5);
        engine.configure(600, TerminalCursorShape::Beam, true);
        let snap = engine.snapshot(&TerminalPalette::kun_dark());
        assert_eq!(snap.cursor.shape, TerminalCursorShape::Beam);
        let lines = "line\r\n".repeat(900);
        engine.feed(lines.as_bytes());
        assert!(engine.scroll_position().1 <= 600);

        engine.feed(b"\x07");
        assert!(engine.take_bell());
        assert!(!engine.take_bell());
    }
}
