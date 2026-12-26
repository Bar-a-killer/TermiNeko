//! Use the shared nutrition model, or the explicitly configured neko-core.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::animation::act;
use crate::api::core::{DEAD_LINE_PREFIX, run};
use crate::api::store::{Store, default_path};

fn split_command(s: &str) -> Vec<String> {
    // A small shlex: whitespace separated words with single or double quotes.
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(ch);
                has = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    has = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn run_with_timeout(mut cmd: Command, timeout: Option<Duration>) -> Result<(i32, String, String), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stdout.read_to_end(&mut s);
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stderr.read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if timeout.is_some_and(|t| start.elapsed() >= t) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timeout".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let out = String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).into_owned();
    Ok((status.code().unwrap_or(1), out, err))
}

pub fn request(op: &str, args: &[&str]) -> Result<Value, String> {
    let data = match std::env::var("NEKO_CORE").ok().filter(|s| !s.is_empty()) {
        Some(core) => {
            let command = if Path::new(&core).is_file() { vec![core] } else { split_command(&core) };
            let Some((program, rest)) = command.split_first() else {
                return Err("neko-core 回傳無效的資料".into());
            };
            let mut cmd = Command::new(program);
            cmd.args(rest).arg(op).args(args);
            let timeout = matches!(op, "feed" | "line" | "status").then(|| Duration::from_secs(5));
            let (code, stdout, stderr) = match run_with_timeout(cmd, timeout) {
                Ok(r) => r,
                Err(e) if e == "timeout" => {
                    return Err(if op == "feed" {
                        "餵食逾時，請查看目前狀態"
                    } else {
                        "讀取狀態逾時"
                    }
                    .into());
                }
                Err(e) => return Err(e),
            };
            if op == "line" && code == 0 {
                return Ok(json!({"message": stdout.trim()}));
            }
            let data: Value = serde_json::from_str(&stdout).map_err(|_| {
                let e = stderr.trim();
                if e.is_empty() {
                    "neko-core 回傳無效的資料".to_string()
                } else {
                    e.to_string()
                }
            })?;
            if code != 0 {
                return Err(data
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| stdout.trim().into()));
            }
            data
        }
        None => {
            let mut req = json!({"op": op});
            if let Some(food) = args.first() {
                req["food"] = json!(food);
            }
            run(&req, &Store::default(), None)
        }
    };
    if data.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(data["error"].as_str().unwrap_or("").to_string());
    }
    Ok(data)
}

pub fn name() -> String {
    request("status", &[])
        .ok()
        .and_then(|r| r["cat"]["name"].as_str().map(str::to_string))
        .unwrap_or_else(|| "TCSG12".into())
}

pub fn feed(food: &str, path: &Path) -> Result<String, String> {
    let result = request("feed", &[food])?;
    if result["cat"]["dead"].as_bool() != Some(true) {
        let name = result["cat"]["name"].as_str().unwrap_or("");
        act("eat", 60.0, 1.0, name, path, 0, 1.0).map_err(|e| e.to_string())?;
    }
    Ok(result["message"].as_str().unwrap_or("").to_string())
}

pub fn rebirth(path: &Path) -> Result<String, String> {
    let result = request("rebirth", &[])?;
    act("jump", 60.0, 1.0, result["cat"]["name"].as_str().unwrap_or(""), path, 0, 1.0).map_err(|e| e.to_string())?;
    Ok(result["message"].as_str().unwrap_or("").to_string())
}

pub struct StatusLine {
    pub text: String,
    pub error: String,
    pub cat: Value,
    op: Option<&'static str>,
    pub dead: bool,
    checked: Option<Instant>,
    saved: Option<Option<std::time::SystemTime>>,
}

impl Default for StatusLine {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusLine {
    pub fn new() -> StatusLine {
        StatusLine {
            text: String::new(),
            error: String::new(),
            cat: json!({}),
            op: None,
            dead: false,
            checked: None,
            saved: None,
        }
    }

    pub fn invalidate(&mut self) {
        self.checked = None;
    }

    pub fn has_cat(&self) -> bool {
        self.cat.as_object().is_some_and(|o| !o.is_empty())
    }

    pub fn get(&mut self, details: bool) -> String {
        let op = if details { "status" } else { "line" };
        let stamp = std::fs::metadata(default_path()).ok().and_then(|m| m.modified().ok());
        let stale = self.checked.is_none_or(|c| c.elapsed() >= Duration::from_secs(30));
        if Some(op) != self.op || self.saved != Some(stamp) || stale {
            match request(op, &[]) {
                Ok(result) => {
                    self.cat = result.get("cat").cloned().unwrap_or_else(|| json!({}));
                    self.text = result.get("message").and_then(Value::as_str).unwrap_or("").to_string();
                    // 外部 neko-core 的 line 指令回傳純文字。
                    self.dead = self
                        .cat
                        .get("dead")
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| self.text.starts_with(DEAD_LINE_PREFIX));
                    self.error.clear();
                }
                Err(e) => {
                    self.cat = json!({});
                    self.error = e.clone();
                    self.text = e;
                }
            }
            self.op = Some(op);
            self.saved = Some(stamp);
            self.checked = Some(Instant::now());
        }
        self.text.clone()
    }
}
