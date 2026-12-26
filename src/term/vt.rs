//! A small VT100/xterm screen model that tracks what the shell drew, so the cat can
//! sit only on blank cells and restore what it covered. Rows and cells carry identities
//! (row ids and write generations) to detect scrolling and overwrites.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Color {
    #[default]
    Default,
    /// 0–7 normal, 8–15 bright.
    Named(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Attrs {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italics: bool,
    pub underscore: bool,
    pub blink: bool,
    pub reverse: bool,
    pub strikethrough: bool,
}

impl Attrs {
    /// The SGR sequence that reproduces these attributes after a reset.
    pub fn sgr(&self) -> String {
        let mut parts = vec!["0".to_string()];
        for (color, base) in [(self.fg, 30u32), (self.bg, 40u32)] {
            parts.push(match color {
                Color::Default => (base + 9).to_string(),
                Color::Named(n) if n < 8 => (base + n as u32).to_string(),
                Color::Named(n) => (base + 60 + (n as u32 - 8)).to_string(),
                Color::Rgb(r, g, b) => format!("{}8;2;{r};{g};{b}", base / 10),
            });
        }
        for (on, code) in [
            (self.bold, "1"),
            (self.italics, "3"),
            (self.underscore, "4"),
            (self.blink, "5"),
            (self.reverse, "7"),
            (self.strikethrough, "9"),
        ] {
            if on {
                parts.push(code.into());
            }
        }
        format!("\x1b[{}m", parts.join(";"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The glyph; empty for the right half of a wide character.
    pub data: String,
    pub attrs: Attrs,
    /// 0 for a never-written cell; otherwise unique per write.
    pub generation: u64,
}

impl Cell {
    fn blank() -> Cell {
        Cell {
            data: " ".into(),
            attrs: Attrs::default(),
            generation: 0,
        }
    }

    pub fn occupied(&self) -> bool {
        self.data != " " || self.attrs.reverse || self.attrs.bg != Color::Default
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub id: u64,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Margins {
    pub top: usize,
    pub bottom: usize,
}

#[derive(Debug, Clone)]
pub struct Cursor {
    pub x: usize,
    pub y: usize,
    pub attrs: Attrs,
    pub hidden: bool,
}

#[derive(Debug, Clone)]
struct Savepoint {
    cursor: Cursor,
    g0_graphics: bool,
    g1_graphics: bool,
    shifted: bool,
    origin: bool,
    wrap: bool,
}

#[derive(Debug, Clone)]
pub struct Screen {
    pub id: u64,
    pub columns: usize,
    pub lines: usize,
    pub rows: Vec<Row>,
    pub cursor: Cursor,
    pub margins: Option<Margins>,
    pub origin_mode: bool,
    pub autowrap: bool,
    insert_mode: bool,
    newline_mode: bool,
    tabstops: BTreeSet<usize>,
    g0_graphics: bool,
    g1_graphics: bool,
    shifted: bool,
    saved: Vec<Savepoint>,
    next_id: u64,
    next_generation: u64,
}

static SCREEN_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn graphics(c: char) -> char {
    match c {
        '_' => '\u{a0}',
        '`' => '◆',
        'a' => '▒',
        'b' => '␉',
        'c' => '␌',
        'd' => '␍',
        'e' => '␊',
        'f' => '°',
        'g' => '±',
        'h' => '␤',
        'i' => '␋',
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        other => other,
    }
}

fn color256(n: u16) -> Color {
    const BASE: [(u8, u8, u8); 16] = [
        (0x00, 0x00, 0x00),
        (0xcd, 0x00, 0x00),
        (0x00, 0xcd, 0x00),
        (0xcd, 0xcd, 0x00),
        (0x00, 0x00, 0xee),
        (0xcd, 0x00, 0xcd),
        (0x00, 0xcd, 0xcd),
        (0xe5, 0xe5, 0xe5),
        (0x7f, 0x7f, 0x7f),
        (0xff, 0x00, 0x00),
        (0x00, 0xff, 0x00),
        (0xff, 0xff, 0x00),
        (0x5c, 0x5c, 0xff),
        (0xff, 0x00, 0xff),
        (0x00, 0xff, 0xff),
        (0xff, 0xff, 0xff),
    ];
    const STEPS: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    match n {
        0..=15 => {
            let (r, g, b) = BASE[n as usize];
            Color::Rgb(r, g, b)
        }
        16..=231 => {
            let i = n - 16;
            Color::Rgb(STEPS[(i / 36) as usize], STEPS[(i / 6 % 6) as usize], STEPS[(i % 6) as usize])
        }
        _ => {
            let v = (8 + (n.min(255) - 232) * 10) as u8;
            Color::Rgb(v, v, v)
        }
    }
}

impl Screen {
    pub fn new(columns: usize, lines: usize) -> Screen {
        let mut s = Screen {
            id: SCREEN_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            columns,
            lines,
            rows: Vec::new(),
            cursor: Cursor {
                x: 0,
                y: 0,
                attrs: Attrs::default(),
                hidden: false,
            },
            margins: None,
            origin_mode: false,
            autowrap: true,
            insert_mode: false,
            newline_mode: false,
            tabstops: BTreeSet::new(),
            g0_graphics: false,
            g1_graphics: false,
            shifted: false,
            saved: Vec::new(),
            next_id: 1,
            next_generation: 1,
        };
        s.reset();
        s
    }

    fn fresh_row(&mut self) -> Row {
        self.next_id += 1;
        Row {
            id: self.next_id,
            cells: vec![Cell::blank(); self.columns],
        }
    }

    fn generation(&mut self) -> u64 {
        self.next_generation += 1;
        self.next_generation
    }

    fn written(&mut self, data: &str, attrs: Attrs) -> Cell {
        let generation = self.generation();
        Cell {
            data: data.into(),
            attrs,
            generation,
        }
    }

    /// Forget the contents of one row, as if it had never been written.
    pub fn clear_row(&mut self, y: usize) {
        if y < self.rows.len() {
            self.rows[y] = self.fresh_row();
        }
    }

    pub fn cell(&self, y: usize, x: usize) -> Option<&Cell> {
        self.rows.get(y).and_then(|r| r.cells.get(x))
    }

    pub fn reset(&mut self) {
        self.rows = (0..self.lines).map(|_| self.fresh_row()).collect();
        self.margins = None;
        self.origin_mode = false;
        self.autowrap = true;
        self.insert_mode = false;
        self.newline_mode = false;
        self.cursor = Cursor {
            x: 0,
            y: 0,
            attrs: Attrs::default(),
            hidden: false,
        };
        self.g0_graphics = false;
        self.g1_graphics = false;
        self.shifted = false;
        self.tabstops = (8..self.columns).step_by(8).collect();
        self.cursor_position(0, 0);
    }

    pub fn resize(&mut self, lines: usize, columns: usize) {
        if lines == self.lines && columns == self.columns {
            return;
        }
        if lines < self.lines {
            self.save_cursor();
            self.cursor_position(0, 0);
            self.delete_lines(self.lines - lines);
            self.restore_cursor();
            self.rows.truncate(lines);
        }
        self.columns = columns;
        for row in &mut self.rows {
            row.cells.resize(columns, Cell::blank());
        }
        while self.rows.len() < lines {
            let row = self.fresh_row();
            self.rows.push(row);
        }
        self.lines = lines;
        self.margins = None;
        self.cursor.y = self.cursor.y.min(lines.saturating_sub(1));
        self.cursor.x = self.cursor.x.min(columns);
    }

    fn bounds(&self) -> (usize, usize) {
        match self.margins {
            Some(m) => (m.top, m.bottom),
            None => (0, self.lines - 1),
        }
    }

    fn ensure_hbounds(&mut self) {
        self.cursor.x = self.cursor.x.min(self.columns - 1);
    }

    fn ensure_vbounds(&mut self, use_margins: bool) {
        let (top, bottom) = match self.margins {
            Some(m) if use_margins || self.origin_mode => (m.top, m.bottom),
            _ => (0, self.lines - 1),
        };
        self.cursor.y = self.cursor.y.clamp(top, bottom);
    }

    // ───────── printing ─────────

    pub fn draw(&mut self, text: &str) {
        for ch in text.chars() {
            let g = if self.shifted { self.g1_graphics } else { self.g0_graphics };
            let ch = if g { graphics(ch) } else { ch };
            let width = super::text::char_width(ch);
            let combining = width == 0 && unicode_width::UnicodeWidthChar::width(ch) == Some(0) && !ch.is_control();
            if self.cursor.x == self.columns {
                if self.autowrap {
                    self.carriage_return();
                    self.linefeed();
                } else if width > 0 {
                    self.cursor.x -= width.min(self.cursor.x);
                }
            }
            if self.insert_mode && width > 0 {
                self.insert_characters(width);
            }
            let attrs = self.cursor.attrs;
            let (x, y) = (self.cursor.x, self.cursor.y);
            if width == 1 {
                let cell = self.written(&ch.to_string(), attrs);
                self.rows[y].cells[x] = cell;
            } else if width == 2 {
                let cell = self.written(&ch.to_string(), attrs);
                self.rows[y].cells[x] = cell;
                if x + 1 < self.columns {
                    let cell = self.written("", attrs);
                    self.rows[y].cells[x + 1] = cell;
                }
            } else if combining {
                let target = if x > 0 {
                    Some((y, x - 1))
                } else if y > 0 {
                    Some((y - 1, self.columns - 1))
                } else {
                    None
                };
                if let Some((ty, tx)) = target {
                    let mut cell = self.rows[ty].cells[tx].clone();
                    cell.data.push(ch);
                    cell.generation = self.generation();
                    self.rows[ty].cells[tx] = cell;
                }
            } else {
                break;
            }
            if width > 0 {
                self.cursor.x = (self.cursor.x + width).min(self.columns);
            }
        }
    }

    /// Feed plain text that may contain C0 controls but no escape sequences.
    pub fn feed_text(&mut self, text: &str) {
        let mut start = 0;
        for (i, ch) in text.char_indices() {
            if (ch as u32) < 0x20 || ch == '\x7f' {
                if start < i {
                    self.draw(&text[start..i]);
                }
                start = i + ch.len_utf8();
                match ch {
                    '\x08' => self.cursor_back(1),
                    '\t' => self.tab(),
                    '\n' | '\x0b' | '\x0c' => self.linefeed(),
                    '\r' => self.carriage_return(),
                    '\x0e' => self.shifted = true,
                    '\x0f' => self.shifted = false,
                    _ => {}
                }
            }
        }
        if start < text.len() {
            self.draw(&text[start..]);
        }
    }

    // ───────── cursor movement ─────────

    pub fn carriage_return(&mut self) {
        self.cursor.x = 0;
    }

    pub fn index(&mut self) {
        let (top, bottom) = self.bounds();
        if self.cursor.y == bottom {
            self.rows.remove(top);
            let row = self.fresh_row();
            self.rows.insert(bottom, row);
        } else {
            self.cursor_down(1);
        }
    }

    pub fn reverse_index(&mut self) {
        let (top, bottom) = self.bounds();
        if self.cursor.y == top {
            self.rows.remove(bottom);
            let row = self.fresh_row();
            self.rows.insert(top, row);
        } else {
            self.cursor_up(1);
        }
    }

    pub fn linefeed(&mut self) {
        self.index();
        if self.newline_mode {
            self.carriage_return();
        }
    }

    fn tab(&mut self) {
        self.cursor.x = self.tabstops.iter().copied().find(|&s| self.cursor.x < s).unwrap_or(self.columns - 1);
    }

    fn cursor_up(&mut self, count: usize) {
        let (top, _) = self.bounds();
        self.cursor.y = (self.cursor.y as i64 - count.max(1) as i64).max(top as i64) as usize;
    }

    fn cursor_down(&mut self, count: usize) {
        let (_, bottom) = self.bounds();
        self.cursor.y = (self.cursor.y + count.max(1)).min(bottom);
    }

    fn cursor_back(&mut self, count: usize) {
        if self.cursor.x == self.columns {
            self.cursor.x -= 1;
        }
        self.cursor.x = self.cursor.x.saturating_sub(count.max(1));
        self.ensure_hbounds();
    }

    fn cursor_forward(&mut self, count: usize) {
        self.cursor.x += count.max(1);
        self.ensure_hbounds();
    }

    /// 1-based line and column; 0 means 1.
    fn cursor_position(&mut self, line: usize, column: usize) {
        let column = column.max(1) - 1;
        let mut line = line.max(1) - 1;
        if let Some(m) = self.margins
            && self.origin_mode
        {
            line += m.top;
            if !(m.top <= line && line <= m.bottom) {
                return;
            }
        }
        self.cursor.x = column;
        self.cursor.y = line;
        self.ensure_hbounds();
        self.ensure_vbounds(false);
    }

    fn cursor_to_column(&mut self, column: usize) {
        self.cursor.x = column.max(1) - 1;
        self.ensure_hbounds();
    }

    fn cursor_to_line(&mut self, line: usize) {
        self.cursor.y = line.max(1) - 1;
        if self.origin_mode
            && let Some(m) = self.margins
        {
            self.cursor.y += m.top;
        }
        self.ensure_vbounds(false);
    }

    pub fn save_cursor(&mut self) {
        self.saved.push(Savepoint {
            cursor: self.cursor.clone(),
            g0_graphics: self.g0_graphics,
            g1_graphics: self.g1_graphics,
            shifted: self.shifted,
            origin: self.origin_mode,
            wrap: self.autowrap,
        });
    }

    pub fn restore_cursor(&mut self) {
        if let Some(sp) = self.saved.pop() {
            self.g0_graphics = sp.g0_graphics;
            self.g1_graphics = sp.g1_graphics;
            self.shifted = sp.shifted;
            self.origin_mode = sp.origin;
            self.autowrap = sp.wrap;
            self.cursor = sp.cursor;
            self.ensure_hbounds();
            self.ensure_vbounds(true);
        } else {
            self.origin_mode = false;
            self.cursor_position(0, 0);
        }
    }

    // ───────── editing ─────────

    fn blank_with_cursor_attrs(&mut self) -> Cell {
        let attrs = self.cursor.attrs;
        self.written(" ", attrs)
    }

    fn erase_cells(&mut self, y: usize, range: std::ops::Range<usize>) {
        for x in range {
            if x < self.columns {
                let cell = self.blank_with_cursor_attrs();
                self.rows[y].cells[x] = cell;
            }
        }
    }

    pub fn erase_in_display(&mut self, how: usize) {
        let rows = match how {
            0 => self.cursor.y + 1..self.lines,
            1 => 0..self.cursor.y,
            2 | 3 => 0..self.lines,
            _ => return,
        };
        let columns = self.columns;
        for y in rows {
            self.erase_cells(y, 0..columns);
        }
        if how == 0 || how == 1 {
            self.erase_in_line(how);
        }
    }

    pub fn erase_in_line(&mut self, how: usize) {
        let x = self.cursor.x;
        let range = match how {
            0 => x..self.columns,
            1 => 0..x + 1,
            2 => 0..self.columns,
            _ => return,
        };
        let y = self.cursor.y;
        self.erase_cells(y, range);
    }

    fn erase_characters(&mut self, count: usize) {
        let (x, y) = (self.cursor.x, self.cursor.y);
        let end = (x + count.max(1)).min(self.columns);
        self.erase_cells(y, x..end);
    }

    fn insert_characters(&mut self, count: usize) {
        let (x, y, columns) = (self.cursor.x, self.cursor.y, self.columns);
        if x >= columns {
            return;
        }
        let count = count.max(1).min(columns - x);
        let row = &mut self.rows[y].cells;
        for _ in 0..count {
            row.insert(x, Cell::blank());
        }
        row.truncate(columns);
    }

    fn delete_characters(&mut self, count: usize) {
        let (x, y, columns) = (self.cursor.x, self.cursor.y, self.columns);
        if x >= columns {
            return;
        }
        let count = count.max(1).min(columns - x);
        let row = &mut self.rows[y].cells;
        row.drain(x..x + count);
        row.resize(columns, Cell::blank());
    }

    fn insert_lines(&mut self, count: usize) {
        let (top, bottom) = self.bounds();
        let y = self.cursor.y;
        if top <= y && y <= bottom {
            for _ in 0..count.max(1).min(bottom - y + 1) {
                self.rows.remove(bottom);
                let row = self.fresh_row();
                self.rows.insert(y, row);
            }
            self.carriage_return();
        }
    }

    fn delete_lines(&mut self, count: usize) {
        let (top, bottom) = self.bounds();
        let y = self.cursor.y;
        if top <= y && y <= bottom {
            for _ in 0..count.max(1).min(bottom - y + 1) {
                self.rows.remove(y);
                let row = self.fresh_row();
                self.rows.insert(bottom, row);
            }
            self.carriage_return();
        }
    }

    fn set_margins(&mut self, top: Option<usize>, bottom: Option<usize>) {
        if top.is_none_or(|t| t == 0) && bottom.is_none() {
            self.margins = None;
            return;
        }
        let current = self.margins.unwrap_or(Margins {
            top: 0,
            bottom: self.lines - 1,
        });
        let top = top.map_or(current.top, |t| t.saturating_sub(1).min(self.lines - 1));
        let bottom = bottom.map_or(current.bottom, |b| b.saturating_sub(1).min(self.lines - 1));
        if bottom > top {
            self.margins = Some(Margins { top, bottom });
            self.cursor_position(0, 0);
        }
    }

    fn select_graphic_rendition(&mut self, params: &[usize]) {
        if params.is_empty() || params == [0] {
            self.cursor.attrs = Attrs::default();
            return;
        }
        let mut a = self.cursor.attrs;
        let mut i = 0;
        while i < params.len() {
            let p = params[i];
            i += 1;
            match p {
                0 => a = Attrs::default(),
                1 => a.bold = true,
                3 => a.italics = true,
                4 => a.underscore = true,
                5 => a.blink = true,
                7 => a.reverse = true,
                9 => a.strikethrough = true,
                22 => a.bold = false,
                23 => a.italics = false,
                24 => a.underscore = false,
                25 => a.blink = false,
                27 => a.reverse = false,
                29 => a.strikethrough = false,
                30..=37 => a.fg = Color::Named((p - 30) as u8),
                39 => a.fg = Color::Default,
                40..=47 => a.bg = Color::Named((p - 40) as u8),
                49 => a.bg = Color::Default,
                90..=97 => a.fg = Color::Named((p - 90 + 8) as u8),
                100..=107 => a.bg = Color::Named((p - 100 + 8) as u8),
                38 | 48 => {
                    let color = match params.get(i) {
                        Some(5) => {
                            let c = params.get(i + 1).map(|&n| color256(n as u16));
                            i += 2;
                            c
                        }
                        Some(2) => {
                            let c = (params.len() >= i + 4).then(|| Color::Rgb(params[i + 1] as u8, params[i + 2] as u8, params[i + 3] as u8));
                            i += 4;
                            c
                        }
                        Some(_) => {
                            i += 1;
                            None
                        }
                        None => None,
                    };
                    if let Some(color) = color {
                        if p == 38 {
                            a.fg = color;
                        } else {
                            a.bg = color;
                        }
                    }
                }
                _ => {}
            }
        }
        self.cursor.attrs = a;
    }

    fn set_mode(&mut self, params: &[usize], private: bool, on: bool) {
        for &p in params {
            match (private, p) {
                (false, 4) => self.insert_mode = on,
                (false, 20) => self.newline_mode = on,
                (true, 6) => {
                    self.origin_mode = on;
                    self.cursor_position(0, 0);
                }
                (true, 7) => self.autowrap = on,
                (true, 25) => self.cursor.hidden = !on,
                _ => {}
            }
        }
    }

    /// Apply one complete escape sequence (starting with ESC).
    pub fn apply_escape(&mut self, token: &str) {
        let body = &token[1..];
        if let Some(csi) = body.strip_prefix('[') {
            self.apply_csi(csi);
            return;
        }
        let mut chars = body.chars();
        match (chars.next(), chars.next()) {
            (Some('c'), None) => self.reset(),
            (Some('D'), None) => self.index(),
            (Some('E'), None) => self.linefeed(),
            (Some('H'), None) => {
                self.tabstops.insert(self.cursor.x);
            }
            (Some('M'), None) => self.reverse_index(),
            (Some('7'), None) => self.save_cursor(),
            (Some('8'), None) => self.restore_cursor(),
            (Some('('), Some(code)) => self.g0_graphics = code == '0',
            (Some(')'), Some(code)) => self.g1_graphics = code == '0',
            (Some('#'), Some('8')) => {
                for y in 0..self.lines {
                    for x in 0..self.columns {
                        let cell = self.written("E", Attrs::default());
                        self.rows[y].cells[x] = cell;
                    }
                }
            }
            _ => {}
        }
    }

    fn apply_csi(&mut self, csi: &str) {
        let Some(last) = csi.chars().last() else {
            return;
        };
        let inner = &csi[..csi.len() - last.len_utf8()];
        let private = inner.starts_with('?');
        let params_text = inner.trim_start_matches('?');
        if params_text.chars().any(|c| !(c.is_ascii_digit() || c == ';')) {
            return; // Secondary DA, intermediates and other variants are not tracked.
        }
        let params: Vec<usize> = if params_text.is_empty() {
            Vec::new()
        } else {
            params_text.split(';').map(|p| p.parse::<usize>().unwrap_or(0).min(9999)).collect()
        };
        let first = params.first().copied().unwrap_or(0);
        let second = params.get(1).copied().unwrap_or(0);
        match last {
            '@' => self.insert_characters(first),
            'A' => self.cursor_up(first),
            'B' | 'e' => self.cursor_down(first),
            'C' | 'a' => self.cursor_forward(first),
            'D' => self.cursor_back(first),
            'E' => {
                self.cursor_down(first);
                self.carriage_return();
            }
            'F' => {
                self.cursor_up(first);
                self.carriage_return();
            }
            'G' | '`' => self.cursor_to_column(first),
            'H' | 'f' => self.cursor_position(first, second),
            'J' => self.erase_in_display(first),
            'K' => self.erase_in_line(first),
            'L' => self.insert_lines(first),
            'M' => self.delete_lines(first),
            'P' => self.delete_characters(first),
            'X' => self.erase_characters(first),
            'd' => self.cursor_to_line(first),
            'g' => match first {
                0 => {
                    self.tabstops.remove(&self.cursor.x);
                }
                3 => self.tabstops.clear(),
                _ => {}
            },
            'h' => self.set_mode(&params, private, true),
            'l' => self.set_mode(&params, private, false),
            'm' if !private => self.select_graphic_rendition(&params),
            'r' if !private => self.set_margins(params.first().copied(), params.get(1).copied()),
            's' if !private => self.save_cursor(),
            'u' if !private => self.restore_cursor(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &Screen, y: usize) -> String {
        s.rows[y].cells.iter().map(|c| c.data.as_str()).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn prints_wraps_and_scrolls() {
        let mut s = Screen::new(5, 3);
        s.feed_text("abcdefg\r\nxy\r\nz\r\nq");
        assert_eq!(text(&s, 0), "xy");
        assert_eq!(text(&s, 1), "z");
        assert_eq!(text(&s, 2), "q");
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut s = Screen::new(6, 2);
        s.feed_text("貓a");
        assert_eq!(s.rows[0].cells[0].data, "貓");
        assert_eq!(s.rows[0].cells[1].data, "");
        assert_eq!(s.cursor.x, 3);
    }

    #[test]
    fn erase_and_cursor_controls() {
        let mut s = Screen::new(10, 3);
        s.feed_text("hello");
        s.apply_escape("\x1b[1;3H");
        s.apply_escape("\x1b[K");
        assert_eq!(text(&s, 0), "he");
        s.apply_escape("\x1b[31m");
        s.feed_text("X");
        assert_eq!(s.rows[0].cells[2].attrs.fg, Color::Named(1));
        assert_eq!(s.rows[0].cells[2].attrs.sgr(), "\x1b[0;31;49m");
        s.apply_escape("\x1b[2J");
        assert_eq!(text(&s, 0), "");
    }

    #[test]
    fn scroll_region_moves_rows() {
        let mut s = Screen::new(4, 4);
        s.feed_text("a\r\nb\r\nc\r\nd");
        let id = s.rows[3].id;
        s.apply_escape("\x1b[2;3r");
        s.apply_escape("\x1b[3;1H");
        s.feed_text("\n");
        assert_eq!(text(&s, 0), "a");
        assert_eq!(text(&s, 1), "c");
        assert_eq!(text(&s, 2), "");
        assert_eq!(s.rows[3].id, id);
    }
}
