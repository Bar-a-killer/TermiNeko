//! ANSI output and keyboard handling for the full-screen and tmux views.

use std::collections::HashMap;
use std::path::Path;

use super::animation::{fit_scale, message, now, read_pane, start_action, state, world_width};
use super::care::{StatusLine, rebirth, request};
use super::colors::{ColorError, apply_fur_color};
use super::scene::scene;
use super::tty::{self, cursor, emit, fit_text, is_printable, printable, sgr, text_width};
use crate::fmt;

#[derive(Default)]
pub struct FurColorPrompt {
    pub value: String,
    pub error: String,
}

impl FurColorPrompt {
    pub fn panel(&self, cols: usize, rows: usize) -> String {
        let lines = [
            "設定毛色".to_string(),
            "輸入六位色碼，例如 #6699CC".into(),
            "輸入 reset 還原原本毛色".into(),
            format!("毛色 > {}_", self.value),
            self.error.clone(),
        ];
        let top = (rows as i64 - lines.len() as i64 - 1).div_euclid(2).max(0) as usize;
        let left = 1.max((cols as i64 - 38).div_euclid(2)) as usize;
        let mut out = String::from("\x1b[0m\x1b[2J");
        for (i, line) in lines.iter().enumerate() {
            out += &cursor(top + i, left);
            out += &fit_text(line, cols.saturating_sub(left + 1));
        }
        out += &cursor(rows.saturating_sub(1), 0);
        out += "Enter 套用  Esc 取消";
        out
    }

    /// Return true when the prompt should close.
    pub fn handle_key(&mut self, ch: char) -> bool {
        if ch == '\x1b' {
            return true;
        }
        if ch == '\r' || ch == '\n' {
            match apply_fur_color(&self.value) {
                Ok(_) => return true,
                Err(ColorError::Invalid(_)) => self.error = "色碼無效，請用 0–9、A–F 共六位".into(),
                Err(ColorError::Io(e)) => self.error = format!("無法儲存毛色：{e}"),
            }
        } else if ch == '\x08' || ch == '\x7f' {
            self.value.pop();
            self.error.clear();
        } else if is_printable(ch) && self.value.chars().count() < 32 {
            self.value.push(ch);
            self.error.clear();
        }
        false
    }
}

pub fn status_panel(status: &StatusLine, cols: usize, rows: usize) -> String {
    let cat = &status.cat;
    let mut title = "貓咪狀態".to_string();
    let mut lines: Vec<String>;
    if !status.has_cat() {
        lines = vec![if status.error.is_empty() {
            "無法讀取貓咪狀態".into()
        } else {
            status.error.clone()
        }];
    } else {
        title += &format!(" · {}", cat["name"].as_str().unwrap_or(""));
        let dead = cat["dead"].as_bool().unwrap_or(false);
        if dead {
            lines = vec!["已死亡，等待重生".into()];
        } else {
            let hunger = match cat["mood"].as_str() {
                Some("starving") => "餓壞了",
                Some("hungry") => "有點餓",
                Some("full") => "很飽",
                _ => "不餓",
            };
            lines = vec![format!("飢餓度    {hunger}")];
            if let Some(rate) = cat.get("hunger_rate") {
                lines.push(format!("飢餓消耗度  {rate} / 100"));
            }
            if let Some(appetite) = cat.get("appetite") {
                lines.push(format!("食慾      {appetite} / 100"));
            }
        }
        lines.push(format!("飽食度    {}%", fmt::g(cat["belly_pct"].as_f64().unwrap_or(0.0))));
        lines.push(format!("體重      {:.2} kg", cat["weight_kg"].as_f64().unwrap_or(0.0)));
        if !dead {
            lines.push(format!("心情      {} / 100", fmt::g(cat["joy"].as_f64().unwrap_or(0.0))));
        }
    }
    let body: Vec<String> = if lines.len() + 3 <= rows {
        [vec![title, String::new()], lines].concat()
    } else {
        [vec![title], lines].concat()
    };
    let top = (rows as i64 - 1 - body.len() as i64).div_euclid(2);
    let left = 1.max((cols as i64 - 36).div_euclid(2)) as usize;
    let mut out = String::from("\x1b[0m\x1b[2J");
    for (i, line) in body.iter().enumerate() {
        let row = (top + i as i64).max(0) as usize;
        out += &cursor(row, left);
        out += &fit_text(&printable(line), cols.saturating_sub(left + 1));
    }
    out += &cursor(rows.saturating_sub(1), 0);
    out += "s 返回動畫  f 毛色  q 離開";
    out
}

fn action_for(c: char) -> Option<&'static str> {
    Some(match c {
        'e' | '1' => "eat",
        'p' | '2' => "pet",
        'b' | '3' => "play",
        'c' | '4' => "call",
        'j' | '5' | ' ' => "jump",
        'n' | '6' => "nap",
        _ => return None,
    })
}

pub fn fullscreen(name: &str, path: &Path) -> std::io::Result<()> {
    let _raw = tty::RawMode::enter()?;
    emit("\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[2J");
    let result = run_fullscreen(name, path);
    emit("\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
    result
}

fn run_fullscreen(name: &str, path: &Path) -> std::io::Result<()> {
    let mut status = StatusLine::new();
    let mut meal_started: Option<f64> = None;
    let mut ready_at: HashMap<&str, f64> = HashMap::new();
    let mut zoom = 1.0f64;
    let (mut message_text, mut until) = (String::new(), 0.0f64);
    let mut show_status = false;
    let mut color_prompt: Option<FurColorPrompt> = None;
    let mut last_view: Option<(usize, usize, bool, bool, bool)> = None;
    let mut last_panel: Option<String> = None;
    loop {
        let (w, rows) = tty::size(0)?;
        let mut out = String::new();
        let fits = w >= 40 && rows >= 8;
        let mut nutrition = if fits { status.get(show_status) } else { String::new() };
        let k = fit_scale(w as f64, (rows as f64 - 1.0) * 2.0 / 30.0 * zoom);
        let width = world_width(w as f64, k);
        let t = now();
        let mut pane = None;
        if fits && !status.dead && (!show_status || meal_started.is_some()) {
            pane = read_pane(path, width);
        }
        if fits && let Some(started) = meal_started {
            match &pane {
                Some(p) if p.start == started && p.script.bowl.is_some() => {
                    if t >= p.start + p.script.marks["eat1"] {
                        meal_started = None;
                        match request("feed", &["dry"]) {
                            Ok(_) => {
                                status.invalidate();
                                until = t;
                                continue; // Refresh satiety and death state before drawing the completed meal.
                            }
                            Err(e) => {
                                message_text = e;
                                until = t + 3.0;
                            }
                        }
                    }
                }
                _ => meal_started = None,
            }
        }

        let view = (w, rows, show_status, status.dead, color_prompt.is_some());
        if Some(view) != last_view {
            out += "\x1b[0m\x1b[2J\x1b[H";
            last_view = Some(view);
            last_panel = None;
        }
        if !fits {
            let keys = if color_prompt.is_some() { "Esc 取消" } else { "q 離開" };
            out += "\x1b[H\x1b[2K";
            out += &fit_text(&format!("視窗太小了（至少 40×8），{keys}"), w.saturating_sub(1));
        } else if color_prompt.is_some() || show_status {
            let panel = match &color_prompt {
                Some(p) => p.panel(w, rows),
                None => status_panel(&status, w, rows),
            };
            if Some(&panel) != last_panel.as_ref() {
                out += &panel;
                last_panel = Some(panel);
            }
        } else if status.dead {
            out += &cursor(rows - 1, 0);
            out += "\x1b[2K";
            out += &fit_text(&format!("R 重生  s 狀態  f 毛色  q 離開  {nutrition}"), w - 1);
        } else {
            let frame = state(pane.as_ref(), t, width, 0, 1.0);
            let cells = scene(&frame, w, 2 * (rows - 1), k, t);
            let mut last = None;
            for r in 0..cells.h {
                out += &cursor(r, 0);
                for &(ch, fg, bg) in cells.row(r) {
                    if Some((fg, bg)) != last {
                        out += &sgr(fg, bg);
                        last = Some((fg, bg));
                    }
                    out.push(char::from_u32(ch).unwrap_or(' '));
                }
            }
            nutrition = nutrition.replacen(&format!(" {name} "), " ", 1);
            let left = if t < until {
                message_text.clone()
            } else {
                format!("{name} {}  {nutrition}", frame.caption)
            };
            let left = format!("  {left}");
            let mut keys = format!("s 狀態  f 毛色  e 吃飯  p 摸摸  b 丟球  c 叫牠  j 跳  n 哄睡  +/- 大小（×{k:.1}）  q 離開");
            if text_width(&left) + text_width(&keys) + 2 > w {
                keys = "s狀態 f毛色 q離開 e吃p摸b球c叫j跳n睡 ±大小".into();
            }
            let width = w - 1;
            let keys = fit_text(&keys, width);
            let left = fit_text(&printable(&left), width.saturating_sub(text_width(&keys)));
            out += &cursor(rows - 1, 0);
            out += "\x1b[0;2m\x1b[2K";
            out += &left;
            out += &" ".repeat(width.saturating_sub(text_width(&left) + text_width(&keys)));
            out += &keys;
            out += "\x1b[0m";
        }
        if !out.is_empty() {
            emit(&out);
        }
        if tty::select(&[0], 0.033).is_empty() {
            continue;
        }
        let data = tty::read(0, 1024)?;
        if data.is_empty() || data.contains(&3) {
            return Ok(());
        }
        if data.first() == Some(&0x1b) && data != b"\x1b" {
            continue; // Navigation keys carry an ESC prefix.
        }
        let text = String::from_utf8_lossy(&data).replace('\u{FFFD}', "");
        for ch in text.chars() {
            if let Some(prompt) = color_prompt.as_mut() {
                if (fits || ch == '\x1b') && prompt.handle_key(ch) {
                    color_prompt = None;
                    break;
                }
                continue;
            }
            if ch == 'q' || ch == '\x1b' {
                return Ok(());
            }
            if matches!(ch, 'f' | 'F') && fits {
                color_prompt = Some(FurColorPrompt::default());
            } else if matches!(ch, 's' | 'S') && fits {
                show_status = !show_status;
            } else if show_status {
                continue;
            } else if status.dead && matches!(ch, 'r' | 'R') {
                if now() < ready_at.get("rebirth").copied().unwrap_or(0.0) {
                    continue;
                }
                message_text = rebirth(path).unwrap_or_else(|e| e);
                until = now() + 3.0;
                status.invalidate();
                ready_at.insert("rebirth", now() + 5.0);
            } else if let Some(what) = action_for(ch)
                && !status.dead
                && fits
            {
                if now() < ready_at.get(what).copied().unwrap_or(0.0) || (what == "eat" && meal_started.is_some()) {
                    continue;
                }
                let attempt = (|| -> Result<(), String> {
                    if what == "pet" || what == "play" {
                        message_text = request(what, &[])?["message"].as_str().unwrap_or("").to_string();
                        status.invalidate();
                    } else if what == "eat" {
                        message_text = format!("{name} 準備吃飯。");
                    } else {
                        message_text = message(what, name).unwrap_or_default();
                    }
                    let started = start_action(what, w as f64, k, path, 0, 1.0).map_err(|e| e.to_string())?;
                    if let Some(p) = read_pane(path, world_width(w as f64, k))
                        && p.start == started
                    {
                        let duration = if what == "eat" { p.script.marks["eat1"] } else { p.script.t };
                        ready_at.insert(what, started + duration);
                    }
                    meal_started = if what == "eat" { Some(started) } else { None };
                    Ok(())
                })();
                if let Err(e) = attempt {
                    message_text = e;
                }
                until = now() + 3.0;
            } else if ch == '+' || ch == '=' {
                zoom = (zoom * 1.25).min(4.0);
            } else if ch == '-' || ch == '_' {
                zoom = (zoom / 1.25).max(0.2);
            } else if ch == '0' {
                zoom = 1.0;
            }
        }
    }
}
