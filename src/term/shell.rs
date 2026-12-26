//! Run a real shell on a PTY and draw the cat only over unused cells.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::mpsc;
use std::time::Instant;

use regex::bytes::Regex;

use super::animation::{Frame, act, fit_scale, now, read_pane, seed_at, state, world_width};
use super::care::{StatusLine, feed, rebirth};
use super::poses::{Anim, Node, clamp, key, special};
use super::scene::{Cell as Px, scene};
use super::tty::{self, cursor, emit, fit_text, printable, sgr, text_width};
use super::vt::{Attrs, Cell, Screen};

pub const WIDTH: usize = 40;
const SYNC_ON: &[u8] = b"\x1b[?2026h";
const SYNC_OFF: &[u8] = b"\x1b[?2026l";

static MARGINS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u)^\x1b\[([0-9;]*)r$").unwrap());
static PRIVATE_MODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u)^\x1b\[\?([0-9;]+)([lh])$").unwrap());
static CELL_EDIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u)^\x1b\[\??([0-9]*)([JKXP@ST])$").unwrap());
static CONTROL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s-u)\x1b(?:\[[0-?]*[ -/]*[@-~]|[\]PX^_].*?(?:\x07|\x1b\\)|[ -/]*[0-~])").unwrap());

pub fn bar_text(text: &str, cols: usize) -> String {
    let width = cols.saturating_sub(1); // Leave the last column clear to avoid terminal wrapping.
    let text = printable(text);
    let mut keys = "Ctrl+] → 1乾糧  2濕食  3零食  R重生";
    if text_width(keys) + 12 > width {
        keys = "Ctrl+] → 1/2/3餵食  R重生";
    }
    if text_width(keys) + 4 > width {
        keys = "Ctrl+] 1–3/R";
    }
    if text_width(keys) + 2 > width {
        return fit_text(keys, width);
    }
    let left = fit_text(&format!(" {text}"), width - text_width(keys) - 2);
    let pad = width.saturating_sub(text_width(&left) + text_width(keys));
    format!("{left}{}{keys}", " ".repeat(pad))
}

fn log(text: &str) {
    if let Some(path) = std::env::var_os("NEKO_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(path)
    {
        let _ = writeln!(file, "{:.2} {text}", now());
    }
}

fn restore_text(cell: &Cell) -> String {
    let data = if cell.data.is_empty() { " " } else { cell.data.as_str() };
    format!("{}{data}", cell.attrs.sgr())
}

type Range = ((usize, usize), (usize, usize));

/// Track the shell surface independently of the actual painted overlay.
pub struct Display {
    pub primary: Screen,
    pub alt: Option<Screen>,
    pending: Vec<u8>,
    pub erased_ranges: Vec<Range>,
    pub bar_erased: bool,
    pub synchronized: bool,
    pub end_sync: bool,
    heat: Vec<f64>,
    occupied: Vec<u128>,
}

impl Display {
    pub fn new(cols: usize, lines: usize) -> Display {
        let mut d = Display {
            primary: Screen::new(cols, lines),
            alt: None,
            pending: Vec::new(),
            erased_ranges: Vec::new(),
            bar_erased: false,
            synchronized: false,
            end_sync: false,
            heat: vec![0.0; cols],
            occupied: Vec::new(),
        };
        d.index();
        d
    }

    pub fn alternate(&self) -> bool {
        self.alt.is_some()
    }

    pub fn screen(&self) -> &Screen {
        self.alt.as_ref().unwrap_or(&self.primary)
    }

    pub fn screen_mut(&mut self) -> &mut Screen {
        self.alt.as_mut().unwrap_or(&mut self.primary)
    }

    pub fn resize(&mut self, cols: usize, lines: usize) {
        self.primary.resize(lines, cols);
        if let Some(alt) = self.alt.as_mut() {
            alt.resize(lines, cols);
        }
        self.heat = vec![0.0; cols];
        self.index();
    }

    /// A bit per occupied column makes searching all 40-column rectangles cheap.
    fn index(&mut self) {
        let scr = self.screen();
        let occupied = scr
            .rows
            .iter()
            .map(|row| {
                let mut mask = 0u128;
                for (col, cell) in row.cells.iter().enumerate().take(128) {
                    if cell.occupied() {
                        mask |= 1 << col;
                    }
                }
                // occupied_at reads columns past 128 from the screen directly.
                mask
            })
            .collect();
        self.occupied = occupied;
    }

    fn occupied_at(&self, row: usize, col: usize) -> bool {
        if col >= 128 {
            return self.screen().cell(row, col).is_some_and(Cell::occupied);
        }
        self.occupied.get(row).is_some_and(|m| m >> col & 1 == 1)
    }

    pub fn process(&mut self, data: &[u8]) -> Vec<u8> {
        self.erased_ranges.clear();
        self.bar_erased = false;
        let mut text = std::mem::take(&mut self.pending);
        text.extend_from_slice(data);
        // Hold back an incomplete UTF-8 character at the end.
        let cut = complete_utf8(&text);
        let tail = text.split_off(cut);
        let mut output: Vec<u8> = Vec::new();
        let mut start = 0;
        while start < text.len() {
            let esc = text[start..].iter().position(|&b| b == 0x1b).map(|p| p + start);
            let end = esc.unwrap_or(text.len());
            if end > start {
                let plain = String::from_utf8_lossy(&text[start..end]).into_owned();
                self.screen_mut().feed_text(&plain);
                output.extend_from_slice(&text[start..end]);
            }
            let Some(esc) = esc else { break };
            let m = CONTROL.find_at(&text, esc).filter(|m| m.start() == esc);
            let incomplete = match m {
                None => true,
                Some(m) => m.end() == esc + 2 && b"[]PX^_".contains(&text[esc + 1]),
            };
            if incomplete {
                self.pending = text[esc..].to_vec();
                break;
            }
            let m = m.unwrap();
            let mut token = text[m.start()..m.end()].to_vec();
            start = m.end();
            let toggle = PRIVATE_MODE.captures(&token).map(|c| (c[1].to_vec(), c[2][0]));
            let mut params: Vec<usize> = Vec::new();
            if let Some((p, which)) = &toggle {
                params = p.split(|&b| b == b';').filter(|s| !s.is_empty()).filter_map(parse_usize).collect();
                if params.iter().any(|p| matches!(p, 47 | 1047 | 1049)) {
                    let enable = *which == b'h';
                    if enable != self.alternate() {
                        self.bar_erased = true;
                        let lines = self.screen().lines;
                        self.erased_ranges.push(((0, 0), (lines, 0)));
                        self.alt = if enable {
                            Some(Screen::new(self.primary.columns, self.primary.lines))
                        } else {
                            None
                        };
                    }
                }
            }
            if let Some(c) = MARGINS.captures(&token) {
                let vals: Vec<&[u8]> = c[1].split(|&b| b == b';').collect();
                let lines = self.screen().lines;
                let top = parse_usize(vals[0]).filter(|&v| v != 0).unwrap_or(1);
                let bottom = if vals.len() > 1 { parse_usize(vals[1]).unwrap_or(0) } else { 0 };
                let bottom = if bottom == 0 { lines } else { bottom.min(lines) };
                token = format!("\x1b[{top};{bottom}r").into_bytes();
            }
            self.apply_control(&token);
            if let Some((p, which)) = &toggle
                && params.contains(&2026)
            {
                self.synchronized = *which == b'h';
                self.end_sync = !self.synchronized;
                if self.end_sync {
                    // Commit the application's update after any replacement pixels.
                    let remaining: Vec<&[u8]> = p.split(|&b| b == b';').filter(|s| !s.is_empty() && parse_usize(s) != Some(2026)).collect();
                    token = if remaining.is_empty() {
                        Vec::new()
                    } else {
                        let mut t = b"\x1b[?".to_vec();
                        t.extend_from_slice(&remaining.join(&b';'));
                        t.push(b'l');
                        t
                    };
                }
            }
            let reset = token == b"\x1bc";
            output.extend_from_slice(&token);
            if reset {
                output.extend_from_slice(format!("\x1b[1;{}r", self.screen().lines).as_bytes());
            }
        }
        self.pending.extend_from_slice(&tail);
        self.index();
        let lines = self.screen().lines.max(1) as f64;
        for col in 0..self.heat.len() {
            let used = (0..self.occupied.len()).filter(|&r| self.occupied_at(r, col)).count() as f64;
            self.heat[col] = self.heat[col] * 0.97 + 0.03 * used / lines;
        }
        output
    }

    /// Track physical edits that can leave blank virtual cells looking unchanged.
    fn apply_control(&mut self, token: &[u8]) {
        let text = String::from_utf8_lossy(token).into_owned();
        if let Some(edit) = CELL_EDIT.captures(token) {
            let count = parse_usize(&edit[1]).unwrap_or(0);
            let op = edit[2][0];
            let scr = self.screen_mut();
            let (y, x) = (scr.cursor.y, scr.cursor.x);
            let (mut first, mut last) = ((y, x), (y, scr.columns));
            match op {
                b'J' | b'K' => {
                    if (1..=3).contains(&count) {
                        first = (if op == b'J' { 0 } else { y }, 0);
                    }
                    last = if count == 1 {
                        (y, x)
                    } else {
                        (if op == b'J' { scr.lines } else { y }, scr.columns)
                    };
                    if op == b'J' && matches!(count, 0 | 2 | 3) {
                        self.bar_erased = true;
                    }
                }
                b'X' => last = (y, x + count.max(1) - 1),
                b'S' | b'T' => {
                    // CSI scroll up/down moves the scroll region without moving the cursor.
                    let (top, bottom) = scr.margins.map_or((0, scr.lines - 1), |m| (m.top, m.bottom));
                    scr.cursor.y = if op == b'S' { bottom } else { top };
                    for _ in 0..(bottom - top + 1).min(count.max(1)) {
                        if op == b'S' {
                            scr.index();
                        } else {
                            scr.reverse_index();
                        }
                    }
                    scr.cursor.y = y;
                    return;
                }
                _ => {}
            }
            self.erased_ranges.push((first, last));
        } else if token == b"\x1bc" {
            self.bar_erased = true;
            let lines = self.screen().lines;
            self.erased_ranges.push(((0, 0), (lines, 0)));
        }
        self.screen_mut().apply_escape(&text);
    }

    pub fn blank(&self, x: i64, y: i64, w: i64, h: i64) -> bool {
        let scr = self.screen();
        if x < 0 || y < 0 || x + w > scr.columns as i64 || y + h > scr.lines as i64 {
            return false;
        }
        for row in y..y + h {
            for col in x..x + w {
                if self.occupied_at(row as usize, col as usize) {
                    return false;
                }
            }
        }
        true
    }

    pub fn clear_of_cursor(&self, y: i64, h: i64) -> bool {
        let cy = self.screen().cursor.y as i64;
        !(y - 1 <= cy && cy <= y + h)
    }

    pub fn spots(&self, h: usize) -> Vec<(f64, usize, usize)> {
        let scr = self.screen();
        let mut options = Vec::new();
        if scr.columns < WIDTH || scr.lines < h {
            return options;
        }
        for x in (0..=scr.columns - WIDTH).step_by(2) {
            let usage: f64 = self.heat[x..x + WIDTH].iter().sum::<f64>() * 10.0;
            for y in 0..=scr.lines - h {
                if self.clear_of_cursor(y as i64, h as i64) && self.blank(x as i64, y as i64, WIDTH as i64, h as i64) {
                    let below = if y + h <= scr.cursor.y { 3.0 } else { 0.0 };
                    let score = -usage + x as f64 * 0.05 + y as f64 * 0.02 + below;
                    options.push((score, x, y));
                }
            }
        }
        options.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        options
    }

    /// Controls for drawing on the physical terminal around the shell cursor.
    pub fn cursor_guard(&self) -> (String, String) {
        let scr = self.screen();
        let origin = scr.origin_mode;
        let row = scr.cursor.y - if origin { scr.margins.map_or(0, |m| m.top) } else { 0 };
        let mut col = scr.cursor.x;
        let restore = if col == scr.columns {
            // CUP alone loses the delayed autowrap at the right margin. Replay
            // the last glyph so the shell's next character still wraps.
            col -= 1;
            if scr.cell(scr.cursor.y, col).is_some_and(|c| c.data.is_empty()) && col > 0 {
                col -= 1;
            }
            let cell = scr.cell(scr.cursor.y, col).cloned().unwrap_or(Cell {
                data: " ".into(),
                attrs: Attrs::default(),
                generation: 0,
            });
            cursor(row, col) + &restore_text(&cell)
        } else {
            cursor(row, col)
        };
        let before = format!("\x1b[?25l{}", if origin { "\x1b[?6l" } else { "" });
        let after = format!("{}{restore}{}", if origin { "\x1b[?6h" } else { "" }, scr.cursor.attrs.sgr());
        (before, after + if scr.cursor.hidden { "" } else { "\x1b[?25h" })
    }

    pub fn decorate(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let (before, after) = self.cursor_guard();
        before + text + &after
    }

    pub fn status_bar(&self, text: &str, cols: usize, rows: usize) -> String {
        let wrap = if self.screen().autowrap { "\x1b[?7h" } else { "" };
        cursor(rows - 1, 0) + "\x1b[?7l\x1b[0;48;5;236;38;5;250m\x1b[2K" + &bar_text(text, cols) + wrap
    }

    pub fn clear_around_prompt(&mut self) -> String {
        let scr = self.screen();
        let row = scr.cursor.y;
        let mut update = String::from("\x1b[0m");
        if row > 0 {
            update += &(cursor(row - 1, scr.columns - 1) + "\x1b[1J");
        }
        if row + 1 < scr.lines {
            update += &(cursor(row + 1, 0) + "\x1b[J");
        }
        let lines = scr.lines;
        let scr = self.screen_mut();
        for other in 0..lines {
            if other != row {
                scr.clear_row(other);
            }
        }
        self.index();
        update
    }

    /// Present the shell bytes and any overlay changes in a single write.
    pub fn packet(&mut self, erased: &[u8], shown: Vec<u8>, update: &str) -> Vec<u8> {
        let mut shown = shown;
        if !erased.is_empty() || !update.is_empty() {
            let mut out = SYNC_ON.to_vec();
            out.extend_from_slice(erased);
            out.extend_from_slice(&shown);
            out.extend_from_slice(self.decorate(update).as_bytes());
            shown = out;
            self.end_sync = !self.synchronized;
        }
        if self.end_sync {
            shown.extend_from_slice(SYNC_OFF);
            self.end_sync = false;
        }
        shown
    }
}

fn parse_usize(b: &[u8]) -> Option<usize> {
    std::str::from_utf8(b).ok()?.parse().ok()
}

/// Length of the prefix that does not end inside a UTF-8 sequence.
fn complete_utf8(b: &[u8]) -> usize {
    let n = b.len();
    for back in 1..=3.min(n) {
        let byte = b[n - back];
        if byte & 0xC0 == 0x80 {
            continue; // continuation byte
        }
        let need = if byte & 0xE0 == 0xC0 {
            2
        } else if byte & 0xF0 == 0xE0 {
            3
        } else if byte & 0xF8 == 0xF0 {
            4
        } else {
            1
        };
        return if need > back { n - back } else { n };
    }
    n
}

/// The cat's walk between two resting spots, one terminal column per frame.
struct Travel {
    col: f64,
    row: i64,
    goal: f64,
    y: i64,
    via: f64,
    edge: bool,
    k: f64,
    cols: usize,
    distance: f64,
    hop: i64,
    facing: f64,
}

impl Iterator for Travel {
    type Item = (Frame, usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        let aim = if self.row != self.y { self.via } else { self.goal };
        let (node, anim);
        if (aim - self.col).abs() >= 0.5 && (self.hop == 0 || self.hop == 1000) {
            let delta = clamp(aim - self.col, -1.0, 1.0);
            self.col += delta;
            self.distance += delta.abs() / self.k;
            self.facing = if delta > 0.0 { 1.0 } else { -1.0 };
            (node, anim) = (Node::Stand, Anim::Walk);
        } else if self.row != self.y && self.edge {
            self.row = self.y;
            self.hop = 1000;
            (node, anim) = (Node::Stand, Anim::Walk);
        } else if self.row != self.y {
            self.hop += 1;
            let mut n = Node::Crouch;
            if self.hop > 2 {
                self.row += if self.y > self.row { 1 } else { -1 };
                n = Node::Air;
            }
            (node, anim) = (n, Anim::Still);
        } else if 0 < self.hop && self.hop < 1000 {
            self.hop = 1000;
            (node, anim) = (Node::Crouch, Anim::Still);
        } else {
            return None;
        }
        let bx = clamp((self.col - WIDTH as f64 / 2.0).round_ties_even(), 0.0, (self.cols - WIDTH) as f64);
        let pose = special(&key(node), anim, now(), self.distance);
        let frame = Frame::new(pose, node, (self.col - bx) / self.k, self.facing, anim);
        Some((frame, bx as usize, self.row.max(0) as usize))
    }
}

pub struct Overlay {
    pos: Option<(usize, usize)>,
    travel: Option<Travel>,
    drawn: HashMap<(usize, usize), Px>,
    wander_at: f64,
}

impl Default for Overlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay {
    pub fn new() -> Overlay {
        Overlay {
            pos: None,
            travel: None,
            drawn: HashMap::new(),
            wander_at: now() + 8.0,
        }
    }

    pub fn paint(&mut self, want: HashMap<(usize, usize), Px>, display: &Display) -> String {
        let mut output = String::new();
        let scr = display.screen();
        for (r, c) in self.drawn.keys() {
            if !want.contains_key(&(*r, *c))
                && let Some(cell) = scr.cell(*r, *c)
            {
                output += &cursor(*r, *c);
                output += &restore_text(cell);
            }
        }
        let mut last = None;
        let mut cells: Vec<_> = want.iter().collect();
        cells.sort_by_key(|(pos, _)| **pos);
        for (&(r, c), &cell) in cells {
            if self.drawn.get(&(r, c)) == Some(&cell) {
                continue;
            }
            let (ch, fg, bg) = cell;
            output += &cursor(r, c);
            if last != Some((fg, bg)) {
                output += &sgr(fg, bg);
                last = Some((fg, bg));
            }
            output.push(char::from_u32(ch).unwrap_or(' '));
        }
        self.drawn = want;
        output
    }

    /// Return the old surface restoration (if needed) and the completed shell output.
    pub fn forward(&mut self, display: &mut Display, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
        if self.drawn.is_empty() {
            return (Vec::new(), display.process(data));
        }
        let old = display.screen();
        let old_id = old.id;
        let (before, after) = display.cursor_guard();
        let mut rows: HashMap<usize, u64> = HashMap::new();
        let mut cells: Vec<((usize, usize), Cell)> = Vec::new();
        for &(r, c) in self.drawn.keys() {
            if let Some(row) = old.rows.get(r) {
                rows.insert(r, row.id);
                if let Some(cell) = row.cells.get(c) {
                    cells.push(((r, c), cell.clone()));
                }
            }
        }
        let shown = display.process(data);
        let new = display.screen();
        // A scroll moves rows even if every underlying cell was blank.
        let moved = new.id != old_id || rows.iter().any(|(&r, &id)| new.rows.get(r).is_none_or(|row| row.id != id));
        let overwritten = cells
            .iter()
            .any(|((r, c), cell)| new.cell(*r, *c).is_none_or(|n| n.generation != cell.generation));
        let cleared = cells
            .iter()
            .any(|((r, c), _)| display.erased_ranges.iter().any(|(first, last)| *first <= (*r, *c) && (*r, *c) <= *last));
        if !(moved || overwritten || cleared) {
            return (Vec::new(), shown);
        }
        let mut erase = String::new();
        for ((r, c), cell) in &cells {
            erase += &cursor(*r, *c);
            erase += &restore_text(cell);
        }
        self.drawn.clear();
        if moved {
            self.pos = None;
            self.travel = None;
        }
        ((before + &erase + &after).into_bytes(), shown)
    }

    fn start_move(&mut self, display: &Display, dest: Option<(usize, usize)>, frame: &Frame, k: f64, h: usize) {
        let start = self.pos;
        self.pos = dest;
        let (Some(start), Some(dest)) = (start, dest) else {
            return;
        };
        if start == dest {
            return;
        }
        let (col, row) = (start.0 as f64 + frame.x * k, start.1 as i64);
        let (goal, y) = (dest.0 as f64 + frame.x * k, dest.1 as i64);
        let half = (17.0 * k).ceil() as i64;
        let cols = display.screen().columns;
        let h = h as i64;
        let band = |a: f64, b: f64, top: i64, bottom: i64| {
            let left = 0.max(a.min(b).round_ties_even() as i64 - half);
            let right = (cols as i64 - 1).min(a.max(b).round_ties_even() as i64 + half);
            left <= right && display.blank(left, top, right - left + 1, bottom - top)
        };
        let mut via = Some(goal);
        let mut edge = false;
        if row != y {
            let mut choices: Vec<i64> = (0..cols as i64).collect();
            choices.sort_by(|a, b| {
                let ka = (*a as f64 - col).abs() + (*a as f64 - goal).abs();
                let kb = (*b as f64 - col).abs() + (*b as f64 - goal).abs();
                ka.partial_cmp(&kb).unwrap()
            });
            via = choices
                .into_iter()
                .map(|x| x as f64)
                .find(|&x| band(x, x, row.min(y), row.max(y) + h) && band(col, x, row, row + h) && band(x, goal, y, y + h));
            if via.is_none() {
                let mut edges = [(-half - 1) as f64, (cols as i64 + half) as f64];
                edges.sort_by(|a, b| ((a - col).abs() + (a - goal).abs()).partial_cmp(&((b - col).abs() + (b - goal).abs())).unwrap());
                via = edges.into_iter().find(|&x| band(col, x, row, row + h) && band(x, goal, y, y + h));
                edge = true;
            }
        }
        match via {
            Some(via) => {
                self.travel = Some(Travel {
                    col,
                    row,
                    goal,
                    y,
                    via,
                    edge,
                    k,
                    cols,
                    distance: 0.0,
                    hop: 0,
                    facing: 1.0,
                });
                log(&format!("go {start:?} -> {dest:?} via {via}"));
            }
            None => log(&format!("no path {start:?} -> {dest:?}")),
        }
    }

    pub fn frame(&mut self, display: &Display, path: &Path, t: f64) -> String {
        let scr = display.screen();
        if display.alternate() || scr.columns < WIDTH {
            self.pos = None;
            self.travel = None;
            return self.paint(HashMap::new(), display);
        }
        let k = fit_scale(WIDTH as f64, clamp(scr.lines as f64 / 33.0, 0.4, 1.0));
        let width = world_width(WIDTH as f64, k);
        let h = (11.0 * k).ceil() as usize;
        let mut fr = state(read_pane(path, width).as_ref(), t, width, 0, 1.0);
        if self.travel.is_none() {
            let vacant = self.pos.is_some_and(|(x, y)| display.blank(x as i64, y as i64, WIDTH as i64, h as i64));
            let safe = vacant && display.clear_of_cursor(self.pos.unwrap().1 as i64, h as i64);
            if !safe || t >= self.wander_at {
                let choices = display.spots(h);
                let mut dest = None;
                if !choices.is_empty() {
                    if safe {
                        let (px, py) = self.pos.unwrap();
                        let seed = seed_at(t, 0);
                        let far: Vec<_> = choices
                            .iter()
                            .take(40)
                            .filter(|c| (c.1 as i64 - px as i64).abs() + (c.2 as i64 - py as i64).abs() >= 4)
                            .collect();
                        dest = if far.is_empty() {
                            self.pos
                        } else {
                            let c = far[((seed >> 8) % far.len() as u64) as usize];
                            Some((c.1, c.2))
                        };
                    } else if let Some((px, py)) = self.pos {
                        let score = |c: &(f64, usize, usize)| c.0 - 0.05 * ((c.1 as f64 - px as f64).abs() + (c.2 as f64 - py as f64).abs());
                        let mut best = &choices[0];
                        for c in &choices[1..] {
                            if score(c) > score(best) {
                                best = c;
                            }
                        }
                        dest = Some((best.1, best.2));
                    } else {
                        dest = Some((choices[0].1, choices[0].2));
                    }
                }
                if vacant {
                    self.start_move(display, dest, &fr, k, h);
                } else {
                    if self.pos != dest {
                        log(&format!("place {dest:?}"));
                    }
                    self.pos = dest;
                }
                self.wander_at = t + if safe { 12.0 + (seed_at(t, 0) % 25) as f64 } else { 8.0 };
            }
        }
        let step = self.travel.as_mut().and_then(Iterator::next);
        let (x, y);
        let stepping = step.is_some();
        if let Some((f, sx, sy)) = step {
            fr = f;
            (x, y) = (sx, sy);
        } else {
            self.travel = None;
            let Some(pos) = self.pos else {
                return self.paint(HashMap::new(), display);
            };
            (x, y) = pos;
            if !display.blank(x as i64, y as i64, WIDTH as i64, h as i64) {
                self.pos = None;
                return self.paint(HashMap::new(), display);
            }
        }
        let cells = scene(&fr, WIDTH, h * 2, k, t);
        let mut want = HashMap::new();
        for r in 0..cells.h {
            for (c, &cell) in cells.row(r).iter().enumerate() {
                if cell.0 != 32 {
                    want.insert((y + r, x + c), cell);
                }
            }
        }
        if stepping && want.keys().any(|&(r, c)| !display.blank(c as i64, r as i64, 1, 1)) {
            self.travel = None;
            log("path blocked");
            want.clear();
        }
        self.paint(want, display)
    }
}

enum CareResult {
    Fed(&'static str, Result<String, String>),
    Reborn(Result<String, String>),
}

fn tcgetpgrp(fd: i32) -> i32 {
    unsafe { libc::tcgetpgrp(fd) }
}

fn doze_scale(display: &Display) -> f64 {
    fit_scale(WIDTH as f64, clamp(display.screen().lines as f64 / 33.0, 0.4, 1.0))
}

fn session(pid: i32, master: i32, mut cols: usize, mut rows: usize, name: &str, path: &Path) -> std::io::Result<()> {
    let mut display = Display::new(cols, 1.max(rows.saturating_sub(1)));
    let mut cat = Overlay::new();
    let mut status = StatusLine::new();
    let (mut armed, mut dozing) = (false, false);
    let mut busy_since: Option<f64> = None;
    let mut pending: Option<mpsc::Receiver<CareResult>> = None;
    let mut rebirth_pending = false;
    let mut clear_at: Option<f64> = None;
    let (mut message, mut last_bar): (String, Option<String>) = (String::new(), None);
    let mut care_ready_at: HashMap<&str, f64> = HashMap::new();
    let (mut until, mut next_frame, mut next_fg) = (0.0f64, 0.0f64, 0.0f64);
    let clock = Instant::now();
    let _raw = tty::RawMode::enter()?;
    emit(&format!("\x1b[0m\x1b[2J\x1b[1;{}r\x1b[H", display.screen().lines));
    let result = (|| -> std::io::Result<()> {
        loop {
            let ready = tty::select(&[0, master], 0.04);
            let t = clock.elapsed().as_secs_f64();
            let new_size = tty::size(0)?;
            if new_size != (cols, rows) {
                let mut update = cat.paint(HashMap::new(), &display);
                if new_size.1 > rows {
                    // The former status row is now part of the shell surface.
                    update += &(cursor(rows - 1, 0) + "\x1b[0m\x1b[2K");
                }
                emit(&display.decorate(&update));
                (cols, rows) = new_size;
                let inner = 1.max(rows.saturating_sub(1));
                tty::set_size(master, cols, inner);
                display.resize(cols, inner);
                cat = Overlay::new();
                let scr = display.screen();
                emit(&(format!("\x1b[1;{inner}r") + &cursor(scr.cursor.y, scr.cursor.x)));
                last_bar = None;
            }
            if ready.contains(&0) {
                let data = tty::read(0, 4096)?;
                if data.is_empty() {
                    break;
                }
                let mut send = Vec::new();
                for b in data {
                    if armed {
                        armed = false;
                        if (49..=51).contains(&b) && pending.is_none() {
                            let food = ["dry", "wet", "treat"][(b - 49) as usize];
                            if t < care_ready_at.get(food).copied().unwrap_or(0.0) {
                                continue;
                            }
                            let (tx, rx) = mpsc::channel();
                            let p = path.to_path_buf();
                            std::thread::spawn(move || {
                                let _ = tx.send(CareResult::Fed(food, feed(food, &p)));
                            });
                            pending = Some(rx);
                            rebirth_pending = false;
                            clear_at = None;
                        } else if (b == b'r' || b == b'R') && pending.is_none() {
                            if t < care_ready_at.get("rebirth").copied().unwrap_or(0.0) {
                                continue;
                            }
                            let (tx, rx) = mpsc::channel();
                            let p = path.to_path_buf();
                            std::thread::spawn(move || {
                                let _ = tx.send(CareResult::Reborn(rebirth(&p)));
                            });
                            pending = Some(rx);
                            rebirth_pending = true;
                            clear_at = None;
                        } else if b == 29 {
                            send.push(b);
                        }
                    } else if b == 29 {
                        armed = true;
                    } else {
                        send.push(b);
                    }
                }
                if !send.is_empty() {
                    clear_at = None;
                    tty::write_all(master, &send)?;
                }
            }
            let (mut erased, mut shown) = (Vec::new(), Vec::new());
            if ready.contains(&master) {
                let data = match tty::read(master, 65536) {
                    Ok(d) => d,
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                    Err(e) => return Err(e),
                };
                if data.is_empty() {
                    break;
                }
                (erased, shown) = cat.forward(&mut display, &data);
                if shown.len() >= 4096 {
                    next_frame = t + 0.15;
                } else if !erased.is_empty() {
                    next_frame = t;
                }
                if display.bar_erased {
                    last_bar = None;
                }
            }
            if t >= next_fg {
                next_fg = t + 0.5;
                let fg = tcgetpgrp(master);
                if fg > 0 && fg != pid && !display.alternate() {
                    match busy_since {
                        None => busy_since = Some(t),
                        Some(since) if t - since > 10.0 && !dozing => {
                            let _ = act("doze", WIDTH as f64, doze_scale(&display), name, path, 0, 1.0);
                            dozing = true;
                        }
                        _ => {}
                    }
                } else {
                    busy_since = None;
                    if dozing {
                        let _ = act("wake", WIDTH as f64, doze_scale(&display), name, path, 0, 1.0);
                        dozing = false;
                    }
                }
            }
            let mut update = String::new();
            if let Some(rx) = &pending
                && let Ok(done) = rx.try_recv()
            {
                let (which, result) = match done {
                    CareResult::Fed(food, r) => (food, r),
                    CareResult::Reborn(r) => ("rebirth", r),
                };
                match result {
                    Err(e) => {
                        message = e;
                        until = t + 4.0;
                    }
                    Ok(text) => {
                        care_ready_at.insert(which, t + 5.0);
                        if rebirth_pending {
                            message = text;
                            until = t + 4.0;
                        } else {
                            message.clear();
                            until = 0.0;
                            clear_at = Some(t + 3.0);
                        }
                        update = cat.paint(HashMap::new(), &display);
                        next_frame = t;
                        last_bar = None;
                    }
                }
                pending = None;
                status.invalidate();
            }
            if let Some(at) = clear_at
                && t >= at
                && !display.alternate()
                && !display.synchronized
                && tcgetpgrp(master) == pid
            {
                update += &cat.paint(HashMap::new(), &display);
                update += &display.clear_around_prompt();
                clear_at = None;
                last_bar = None;
                next_frame = t;
            }
            let nutrition = status.get(false);
            if t >= next_frame {
                next_frame = t + 0.08;
                update += &if status.dead {
                    cat.paint(HashMap::new(), &display)
                } else {
                    cat.frame(&display, path, now())
                };
            }
            let text = if pending.is_some() {
                if rebirth_pending {
                    "重生中…".to_string()
                } else {
                    "餵食中…".to_string()
                }
            } else if t < until {
                message.clone()
            } else if nutrition.is_empty() {
                name.to_string()
            } else {
                nutrition
            };
            if Some(&text) != last_bar.as_ref() {
                update += &display.status_bar(&text, cols, rows);
                last_bar = Some(text);
            }
            let packet = display.packet(&erased, shown, &update);
            if !packet.is_empty() {
                tty::emit_bytes(&packet);
            }
        }
        Ok(())
    })();
    if dozing {
        let _ = act("wake", WIDTH as f64, 1.0, name, path, 0, 1.0);
    }
    let cleanup = cat.paint(HashMap::new(), &display);
    emit(&(display.decorate(&cleanup) + "\x1b[r" + &cursor(rows - 1, 0) + "\x1b[0m\x1b[2K"));
    result
}

pub fn shell(name: &str, path: &Path) -> std::io::Result<i32> {
    if std::env::var_os("NEKO_SHELL").is_some() {
        eprintln!("已經在 neko shell 裡了。");
        return Ok(1);
    }
    let (cols, rows) = tty::size(0)?;
    let mut master: libc::c_int = -1;
    let ws = libc::winsize {
        ws_row: 1.max(rows.saturating_sub(1)) as u16,
        ws_col: cols.max(1) as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let pid = unsafe { libc::forkpty(&mut master, std::ptr::null_mut(), std::ptr::null(), &ws) };
    if pid < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if pid == 0 {
        // SAFETY: in the child, exec the shell or exit.
        unsafe {
            std::env::set_var("NEKO_SHELL", "1");
        }
        let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        let c = std::ffi::CString::new(sh.clone()).unwrap_or_else(|_| std::ffi::CString::new("/bin/sh").unwrap());
        let argv = [c.as_ptr(), std::ptr::null()];
        unsafe { libc::execvp(c.as_ptr(), argv.as_ptr()) };
        let msg = format!("neko: {}\n", std::io::Error::last_os_error());
        unsafe {
            libc::write(2, msg.as_ptr().cast(), msg.len());
            libc::_exit(1);
        }
    }
    let result = session(pid, master, cols, rows, name, path);
    unsafe { libc::close(master) };
    let mut status = 0;
    unsafe { libc::waitpid(pid, &mut status, 0) };
    result?;
    Ok(if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        -libc::WTERMSIG(status)
    } else {
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(display: &Display, y: usize) -> String {
        display.screen().rows[y]
            .cells
            .iter()
            .map(|c| if c.data.is_empty() { "" } else { c.data.as_str() })
            .collect()
    }

    fn with_cat() -> Overlay {
        let mut cat = Overlay::new();
        cat.drawn.insert((10, 50), ('▀' as u32, 0x123456, 0));
        cat
    }

    #[test]
    fn shell_buffers_split_sequences_and_restores_primary_screen() {
        let mut display = Display::new(80, 23);
        assert_eq!(display.process(b"hello\x1b["), b"hello");
        assert_eq!(display.process(b"r"), b"\x1b[1;23r");
        display.process(b"\x1b[?1049h");
        assert!(display.alternate());
        display.process("編輯".as_bytes());
        display.process(b"\x1b[?1049l");
        assert!(!display.alternate());
        assert!(row(&display, 0).starts_with("hello"));
        assert!(!display.blank(0, 0, 5, 1));
        assert!(display.blank(5, 0, 40, 1));
    }

    #[test]
    fn prompt_edits_leave_cat_and_bar_intact() {
        let mut display = Display::new(80, 23);
        let mut cat = with_cat();
        // ZLE sends these in separate PTY reads, including split UTF-8 and CSI.
        let parts: [&[u8]; 10] = [
            b"neko% ",
            b"\xe8",
            b"\xb2\x93",
            b"\x08",
            b"\x1b[",
            b"K",
            b"\x1b[31m",
            b"a\x1b[0m",
            b"\x1b[11;60H\x1b[K",
            b"\x1b[1;1H\n",
        ];
        let mut sent = Vec::new();
        for part in parts {
            let (erase, shown) = cat.forward(&mut display, part);
            assert!(erase.is_empty());
            assert!(!cat.drawn.is_empty());
            assert!(!display.bar_erased);
            sent.extend(shown);
        }
        assert_eq!(sent, parts.concat());
    }

    #[test]
    fn feeding_message_fits_on_one_terminal_row() {
        for cols in [1, 12, 24, 40, 80] {
            let text = bar_text("吃了 40 克\r\n（50 kcal）\t吃飽了", cols);
            assert!(text.chars().all(|c| !c.is_control()));
            assert!(super::super::tty::text_width(&text) < cols);
        }
    }

    #[test]
    fn status_bar_stays_on_bottom_row_and_restores_shell_mode() {
        for wrap in [true, false] {
            let mut display = Display::new(40, 4);
            let mut terminal = Display::new(40, 5);
            let toggle: &[u8] = if wrap { b"\x1b[?7h" } else { b"\x1b[?7l" };
            let first = display.process(&[toggle, b"prompt> "].concat());
            terminal.process(&first);
            for text in ["餵食中…", "肚子49%"] {
                let update = display.status_bar(text, 40, 5);
                let packet = display.packet(b"", Vec::new(), &update);
                terminal.process(&packet);
                assert!(row(&terminal, 4).trim().starts_with(text));
                assert_eq!(row(&terminal, 0).trim(), "prompt>");
                assert_eq!((terminal.screen().cursor.y, terminal.screen().cursor.x), (0, 8));
                assert_eq!(terminal.screen().autowrap, wrap);
            }
        }
    }

    #[test]
    fn output_displacing_the_cat_restores_old_surface() {
        let outputs: [&[u8]; 4] = [b"\x1b[11;51H\x1b[K", b"\x1b[23;1H\n", b"\x1b[S", b"\x1b[?1049h"];
        for output in outputs {
            let mut display = Display::new(80, 23);
            let mut cat = with_cat();
            let (erase, shown) = cat.forward(&mut display, output);
            assert!(erase.windows(8).any(|w| w == b"\x1b[11;51H"), "{output:?}");
            assert_eq!(shown, output);
            assert!(cat.drawn.is_empty());
        }
    }

    #[test]
    fn cursor_restoration_preserves_wide_glyph_at_wrap_boundary() {
        let mut display = Display::new(8, 4);
        display.process("123456貓".as_bytes());
        assert_eq!(display.screen().cursor.x, 8);
        let decorated = display.decorate("\x1b[3;2H!");
        display.process(decorated.as_bytes());
        display.process(b"a");
        assert_eq!(row(&display, 0), "123456貓");
        assert_eq!(row(&display, 1), "a       ");
    }

    #[test]
    fn shell_and_cat_finish_one_synchronized_update() {
        let mut display = Display::new(80, 23);
        let mut cat = with_cat();
        let (e, s) = cat.forward(&mut display, SYNC_ON);
        assert_eq!(display.packet(&e, s, ""), SYNC_ON);
        let data = b"\x1b[2J";
        let (e, s) = cat.forward(&mut display, &[&data[..], SYNC_OFF].concat());
        let packet = display.packet(&e, s, "▀");
        assert!(display.bar_erased);
        let find = |needle: &[u8]| packet.windows(needle.len()).position(|w| w == needle).unwrap();
        assert!(find(b"\x1b[11;51H") < find(data) && find(data) < find("▀".as_bytes()));
        assert_eq!(packet.windows(SYNC_OFF.len()).filter(|w| *w == SYNC_OFF).count(), 1);
        assert!(packet.ends_with(SYNC_OFF));
        let (e, s) = cat.forward(&mut display, b"a");
        assert_eq!(display.packet(&e, s, ""), b"a");
    }
}
