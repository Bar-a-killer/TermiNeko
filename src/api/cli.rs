//! neko-core：終端機版和 Claude Code 外掛用來問貓、對貓做事的指令。

use serde_json::{Map, Value, json};

use super::core;
use super::store::Store;

pub const HELP: &str = "neko-core：終端機版和 Claude Code 外掛用來問貓、對貓做事的指令。

    neko-core status                 貓現在的狀態（JSON）
    neko-core line                   一行狀態（純文字，給 tmux 狀態列）
    neko-core feed dry [克]          餵食，馬上吃完（dry / wet / treat）
    neko-core pet | play             摸摸、丟球
    neko-core rename 小黑            改名
    neko-core advance 6              快轉 6 小時（測試用）
    neko-core rebirth                保留名字和紀錄，恢復初始狀態
    neko-core adopt [名字]           重新領養
    neko-core log [筆數]             最近的紀錄

計算和存檔全部在 neko::api::core / neko::api::model，這裡只負責解析指令。
";

pub fn parse(argv: &[String]) -> Value {
    let Some((op, rest)) = argv.split_first() else {
        return json!({"op": "status"});
    };
    let mut req = Map::new();
    req.insert("op".into(), json!(op));
    match op.as_str() {
        "feed" => {
            if let Some(food) = rest.first() {
                req.insert("food".into(), json!(food));
            }
            if let Some(grams) = rest.get(1) {
                req.insert("grams".into(), json!(grams));
            }
        }
        "rename" => {
            req.insert("name".into(), json!(rest.join(" ")));
        }
        "advance" => {
            req.insert("hours".into(), rest.first().map_or(Value::Null, |h| json!(h)));
        }
        "adopt" => {
            let name = rest.join(" ");
            req.insert("name".into(), if name.is_empty() { Value::Null } else { json!(name) });
        }
        "log" => {
            if let Some(limit) = rest.first() {
                req.insert("limit".into(), json!(limit));
            }
        }
        _ => {}
    }
    Value::Object(req)
}

pub fn main(args: &[String]) -> i32 {
    if matches!(args.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        println!("{HELP}");
        return 0;
    }
    let res = core::run(&parse(args), &Store::default(), None);
    let ok = res["ok"].as_bool().unwrap_or(false);
    if args.first().map(String::as_str) == Some("line") && ok {
        println!("{}", res["message"].as_str().unwrap_or(""));
    } else {
        println!("{res}");
    }
    if ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_commands() {
        assert_eq!(parse(&[]), json!({"op": "status"}));
        assert_eq!(parse(&args(&["feed", "wet", "30"])), json!({"op": "feed", "food": "wet", "grams": "30"}));
        assert_eq!(parse(&args(&["rename", "小", "黑"])), json!({"op": "rename", "name": "小 黑"}));
        assert_eq!(parse(&args(&["adopt"])), json!({"op": "adopt", "name": null}));
    }
}
