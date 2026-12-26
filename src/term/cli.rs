//! `neko` 指令。

use std::io::Write;
use std::time::{Duration, Instant};

use super::animation::{act, now, read_pane, state};
use super::care::{self, StatusLine};
use super::poses::{Anim, Node, clamp, key, special};
use super::scene;
use crate::api::store::default_path;
use crate::fmt;

pub const HELP: &str = "neko                      全螢幕的貓（s 切換狀態，f 改毛色，q 離開）
neko shell                貓住在終端機的空白處（exit 離開）
neko line                 印一行狀態
neko color [RRGGBB|reset] 查看、設定或還原終端機貓咪毛色
neko portrait             印出 Codex 對話的像素貓
neko pane                 顯示共用動作的像素貓動畫
neko feed [dry|wet|treat] 餵食
neko stream <寬> [倍率] [fps]  Claude Code 動畫串流
neko raster <寬> [倍率]        輸出一格畫面
neko do <動作> <寬> [倍率]     eat pet play call jump nap look paw doze wake
neko pose <姿勢|walk|run> [面向] [倍率] [距離] [扭轉]
neko dump <寬> [倍率]          印出目前畫面
neko trace [寬]               檢查動作銜接及耳尖位置";

/// Python's `str.title`.
fn title(s: &str) -> String {
    let mut out = String::new();
    let mut prev = false;
    for ch in s.chars() {
        if prev {
            out.extend(ch.to_lowercase());
        } else {
            out.extend(ch.to_uppercase());
        }
        prev = ch.is_alphabetic();
    }
    out
}

/// Python's `int(text)`.
fn py_int(text: &str) -> Option<i64> {
    let t = text.trim().replace('_', "");
    if text.trim().starts_with('_') || text.trim().ends_with('_') || text.contains("__") {
        return None;
    }
    t.parse().ok()
}

fn py_float(text: &str) -> Option<f64> {
    crate::api::core::py_float(&serde_json::Value::String(text.into())).filter(|n| n.is_finite())
}

enum Error {
    Message(String),
    Pipe,
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            Error::Pipe
        } else {
            Error::Message(e.to_string())
        }
    }
}

impl From<String> for Error {
    fn from(e: String) -> Self {
        Error::Message(e)
    }
}

fn print(text: &str) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()?;
    Ok(())
}

fn dispatch(args: &[String]) -> Result<i32, Error> {
    let cmd = args.first().map_or("", String::as_str);
    let path = default_path().with_file_name("pane.json");
    let arg = |i: usize, default: &str| args.get(i).cloned().unwrap_or_else(|| default.to_string());
    let int = |i: usize, default: i64| args.get(i).and_then(|a| py_int(a)).unwrap_or(default);
    let float = |i: usize, default: f64| args.get(i).and_then(|a| py_float(a)).unwrap_or(default);

    if matches!(cmd, "do" | "dump" | "portrait") {
        let mut status = StatusLine::new();
        let text = status.get(false);
        if status.dead {
            print(&format!("{text}\n"))?;
            return Ok(0);
        }
    }
    match cmd {
        "line" => {
            let result = care::request("line", &[])?;
            print(&format!("{}\n", result["message"].as_str().unwrap_or("")))?;
        }
        "color" => {
            use super::appearance::load_coat;
            use super::colors::{ColorError, apply_fur_color, fur_color};
            if args.len() > 2 {
                return Err(Error::Message("用法：neko color [RRGGBB|reset]".into()));
            }
            let mut rgb = if args.len() == 2 {
                apply_fur_color(&args[1]).map_err(|e| match e {
                    ColorError::Invalid(m) => m,
                    ColorError::Io(e) => e.to_string(),
                })?
            } else {
                fur_color()?
            };
            if rgb.is_none()
                && let Some(coat) = load_coat()
            {
                rgb = Some(coat.main);
            }
            print(&match rgb {
                None => "終端機毛色：預設橘色\n".to_string(),
                Some(rgb) => format!("終端機毛色：#{rgb:06X}\n"),
            })?;
        }
        "do" => {
            let text = act(&arg(1, ""), int(2, 60) as f64, float(3, 1.0), &care::name(), &path, 0, 1.0)?;
            print(&format!("{text}\n"))?;
        }
        "feed" => print(&format!("{}\n", care::feed(&arg(1, "dry"), &path)?))?,
        "trace" => super::diagnostics::trace(int(1, 60) as f64),
        #[cfg(unix)]
        "" | "pane" => {
            let pane = if cmd.is_empty() {
                path.with_file_name("pane-term.json")
            } else {
                path.clone()
            };
            super::terminal::fullscreen(&care::name(), &pane)?;
        }
        #[cfg(unix)]
        "shell" => return Ok(super::shell::shell(&care::name(), &path)?),
        "portrait" => print(&scene::portrait(&path))?,
        "pose" => {
            let label = arg(1, "sit");
            let node = Node::from_name(&title(&label)).unwrap_or(Node::Stand);
            let (f, k, d, twist) = (float(2, 1.0), float(3, 1.0), float(4, 0.0), float(5, 0.0));
            let pose = if label == "walk" || label == "run" {
                special(&key(node), Anim::from_name(&title(&label)).unwrap_or(Anim::Walk), 0.0, d)
            } else {
                key(node)
            };
            if k <= 0.0 {
                return Err(Error::Message("倍率必須大於零".into()));
            }
            let w = (40.0 * k) as usize;
            let h = (22.0 * k).ceil() as usize;
            let layer = scene::render(&pose, w, h, k, 20.0, f, 0.0, twist, None).0;
            print(&format!("{} f={}\n{}", node.name(), fmt::g(f), scene::rows_text(&layer)))?;
        }
        "dump" => {
            let (w, k) = (clamp(int(1, 60) as f64, 40.0, 400.0), float(2, 1.0));
            if k <= 0.0 {
                return Err(Error::Message("倍率必須大於零".into()));
            }
            let width = (w / k).max(40.0);
            let fr = state(read_pane(&path, width).as_ref(), now(), width, 0, 1.0);
            let layer = scene::pixels(&fr, w as usize, (22.0 * k).ceil() as usize, k, None).0;
            print(&format!(
                "{}  x={:.1} f={:.2} node={} anim={}\n{}",
                fr.caption,
                fr.x,
                fr.f,
                fr.node.name(),
                fr.anim.name(),
                scene::rows_text(&layer)
            ))?;
        }
        "raster" | "stream" => {
            let (w, k, fps) = (int(1, 60) as f64, float(2, 1.0), float(3, 15.0).max(0.01));
            let name = care::name();
            let mut status = StatusLine::new();
            let deadline = Instant::now() + Duration::from_secs(12 * 3600);
            let (mut last, mut sent) = (String::new(), None::<Instant>);
            while Instant::now() < deadline {
                let start = Instant::now();
                let (frame, busy) = scene::raster(w, k, &name, &path, &mut status);
                if cmd == "raster" {
                    print(&frame)?;
                    break;
                }
                if frame != last || sent.is_none_or(|s| start - s >= Duration::from_secs(1)) {
                    print(&format!("{frame}\x1e"))?;
                    last = frame;
                    sent = Some(start);
                }
                let rate = if busy { fps } else { fps.min(5.0) };
                let wait = (1.0 / rate - start.elapsed().as_secs_f64()).max(0.005);
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
        }
        _ => print(&format!("{HELP}\n"))?,
    }
    Ok(0)
}

pub fn main(args: &[String]) -> i32 {
    match dispatch(args) {
        Ok(code) => code,
        Err(Error::Pipe) => 0,
        Err(Error::Message(m)) => {
            eprintln!("neko: {m}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_title_and_int() {
        assert_eq!(title("sit"), "Sit");
        assert_eq!(title("eAT low"), "Eat Low");
        assert_eq!(py_int(" 60 "), Some(60));
        assert_eq!(py_int("1_0"), Some(10));
        assert_eq!(py_int("6.5"), None);
    }
}
