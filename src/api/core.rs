//! 所有對貓的操作：給 neko-core 指令（終端機版、Claude Code 外掛）用，狀態格式和 HTTP API 共用。
//!
//! 每個操作是一個 JSON 物件（`{"op": "feed", "food": "dry"}`），回傳也是 JSON：
//! 成功 `{"ok": true, "message": "...", "cat": {...}}`，失敗 `{"ok": false, "error": "..."}`。

use serde_json::{Map, Value, json};

use super::model::Cat;
use super::model::{CatError, FACTOR, FOODS, Food, IDEAL, Mood, food, need, unix_now};
use super::store::Store;
use crate::fmt::{self, round_to};

pub const BODY: [&str; 10] = ["", "過瘦", "過瘦", "偏瘦", "理想", "理想", "過重", "過重", "肥胖", "肥胖"]; // BCS 1–9 的說法
pub const DEAD_LINE_PREFIX: &str = "已死亡 ";

/// 貓現在的狀態（畫面需要的都在這裡，終端機版不自己算）。
pub fn status(c: &Cat, now: Option<f64>) -> Value {
    let n = now.unwrap_or_else(unix_now);
    let nd = need(c.w);
    let daily_burn = nd * c.burn_multiplier();
    let mut formula = format!("70 × {:.2}^0.75 × {}", c.w, fmt::g(FACTOR));
    if c.burn_multiplier() != 1.0 {
        formula += &format!(" × {}", fmt::g(c.burn_multiplier()));
    }
    let dry = food("dry").unwrap();
    let cap: f64 = if c.dead { 150.0 } else { 149.9 };
    let mut m = Map::new();
    m.insert("name".into(), json!(c.name));
    m.insert("dead".into(), json!(c.dead));
    m.insert("weight_kg".into(), json!(round_to(c.w, 3)));
    m.insert("ideal_kg".into(), json!(IDEAL));
    m.insert("bcs".into(), json!(c.bcs()));
    m.insert("need_kcal".into(), json!(round_to(daily_burn, 1)));
    m.insert("hunger_rate".into(), json!(c.hunger_rate));
    m.insert("appetite".into(), json!(c.appetite));
    m.insert("belly_kcal".into(), json!(round_to(c.belly, 1)));
    m.insert("belly_pct".into(), json!(cap.min(round_to(c.belly / nd * 100.0, 1))));
    m.insert("joy".into(), json!(round_to(c.joy, 1)));
    m.insert("mood".into(), json!(c.mood().value()));
    m.insert("face".into(), json!(c.face()));
    m.insert("fed_today_kcal".into(), json!(round_to(c.fed_today, 1)));
    let end = if c.dead { c.t } else { n };
    m.insert("age_days".into(), json!(round_to((end - c.born) / 86400.0, 2)));
    m.insert("bowl_g".into(), json!(round_to(c.bowl_g, 1)));
    // 給人看的說明（API、外掛顯示用）
    m.insert("body".into(), json!(BODY[c.bcs() as usize]));
    m.insert("belly_hours".into(), json!(round_to(c.belly / daily_burn * 24.0, 1)));
    let dry_g = fmt::round_int(daily_burn / c.satiety_multiplier() / dry.kcal_per_kg * 1000.0) as i64;
    m.insert("need_dry_g".into(), json!(dry_g));
    m.insert("need_formula".into(), json!(format!("{formula} = {daily_burn:.0} kcal")));
    let last = c.log.last().map(|(a, b)| format!("{a}  {b}")).unwrap_or_default();
    m.insert("last_log".into(), json!(last));
    Value::Object(m)
}

/// 一行狀態（tmux 狀態列用），例如 (^.^) 芝麻 3.99kg 肚子17%
pub fn line(c: &Cat) -> String {
    let pct = fmt::round_int(c.belly / need(c.w) * 100.0) as i64;
    if c.dead {
        return format!("{DEAD_LINE_PREFIX}{} 肚子{pct}%，等待重生", c.name);
    }
    let m = c.mood();
    let face = if m == Mood::Starving {
        "(>.<)!".to_string()
    } else {
        format!("({})", c.face())
    };
    format!("{face} {} {:.2}kg 肚子{}%", c.name, c.w, pct.min(149))
}

/// 操作的參數不對，或貓現在不能做這件事。
fn op_error(msg: impl Into<String>) -> CatError {
    CatError::Invalid(msg.into())
}

/// Python 的 `float(x)`：數字、布林與數字字串都可以。
pub fn py_float(x: &Value) -> Option<f64> {
    match x {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let t = s.trim().replace('_', "");
            match t.to_ascii_lowercase().as_str() {
                "inf" | "+inf" | "infinity" | "+infinity" => Some(f64::INFINITY),
                "-inf" | "-infinity" => Some(f64::NEG_INFINITY),
                "nan" | "+nan" | "-nan" => Some(f64::NAN),
                _ => t.parse().ok(),
            }
        }
        _ => None,
    }
}

/// Python 的 `str(x)`。
pub fn py_str(x: &Value) -> String {
    match x {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        other => other.to_string(),
    }
}

fn num(req: &Map<String, Value>, key: &str, default: Option<f64>, lo: f64, hi: f64) -> Result<f64, CatError> {
    let v = match req.get(key) {
        None | Some(Value::Null) if default.is_none() => {
            return Err(op_error(format!("缺少 {key}")));
        }
        None => default.unwrap(),
        Some(Value::Null) => return Err(op_error(format!("缺少 {key}"))),
        Some(x) => py_float(x).ok_or_else(|| op_error(format!("{key} 要是數字")))?,
    };
    if !(lo < v && v <= hi) {
        return Err(op_error(format!("{key} 要在 {}～{} 之間", fmt::g(lo), fmt::g(hi))));
    }
    Ok(v)
}

fn food_of(req: &Map<String, Value>) -> Result<&'static Food, CatError> {
    let key = req.get("food").map(py_str).unwrap_or_else(|| "dry".into());
    food(&key).ok_or_else(|| {
        let keys: Vec<&str> = FOODS.iter().map(|f| f.key).collect();
        op_error(format!("沒有這種食物：{key}（可以用 {}）", keys.join("、")))
    })
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// 對貓做一個操作，回傳要顯示的訊息（沒有就 None）。
pub fn apply(c: &mut Cat, req: &Map<String, Value>, now: Option<f64>) -> Result<Option<String>, CatError> {
    let n = now.unwrap_or_else(unix_now);
    let op = req.get("op").map(py_str).unwrap_or_else(|| "None".into());
    let msg = match op.as_str() {
        "status" => return Ok(None),
        "feed" => {
            let f = food_of(req)?;
            let grams = num(req, "grams", Some(f.default_g), 0.0, 500.0)?;
            c.feed(f, grams, n)?
        }
        "pet" => c.pet()?,
        "play" => c.play(n)?,
        "rename" => {
            let name = req.get("name").map(py_str).unwrap_or_default();
            c.rename(&name, n)?
        }
        "advance" => {
            let hours = num(req, "hours", None, 0.0, 24.0 * 30.0)?;
            c.advance(hours, n)?
        }
        "rebirth" => c.rebirth(n),
        "adopt" => {
            c.require_alive()?;
            let name = if truthy(req.get("name")) { req.get("name").map(py_str) } else { None };
            *c = Cat::new(name.as_deref(), n);
            format!("領養了 {}。", c.name)
        }
        _ => return Err(op_error(format!("不認得的操作：{op}"))),
    };
    Ok(Some(msg))
}

fn log_limit(v: Option<&Value>) -> Result<usize, CatError> {
    let bad = || op_error("limit 要是 1～60 的整數");
    let limit = match v {
        None => 20,
        Some(Value::Number(n)) => n.as_i64().ok_or_else(bad)?,
        Some(Value::String(s)) => s.trim().replace('_', "").parse::<i64>().map_err(|_| bad())?,
        Some(_) => return Err(bad()),
    };
    if !(1..=60).contains(&limit) {
        return Err(bad());
    }
    Ok(limit as usize)
}

/// 讀檔 → 算到現在 → 做操作 → 存檔，回傳結果。
pub fn run(req: &Value, store: &Store, now: Option<f64>) -> Value {
    let empty = Map::new();
    let req = req.as_object().unwrap_or(&empty);
    let op = req.get("op").map(py_str).unwrap_or_default();
    let fail = |e: String| json!({"ok": false, "error": e});
    let n = now.unwrap_or_else(unix_now);
    let outcome = match op.as_str() {
        "log" => {
            let limit = match log_limit(req.get("limit")) {
                Ok(l) => l,
                Err(e) => return fail(e.to_string()),
            };
            store.edit(Some(n), true, |c| {
                let start = c.log.len().saturating_sub(limit);
                let log: Vec<Value> = c.log[start..].iter().map(|(a, b)| json!({"time": a, "message": b})).collect();
                Ok::<_, CatError>(json!({"ok": true, "log": log, "cat": status(c, Some(n))}))
            })
        }
        "line" => store.edit(Some(n), true, |c| {
            Ok::<_, CatError>(json!({"ok": true, "message": line(c), "cat": status(c, Some(n))}))
        }),
        _ => store.edit(Some(n), op == "status", |c| {
            let msg = apply(c, req, Some(n))?;
            Ok(json!({"ok": true, "message": msg, "cat": status(c, Some(n))}))
        }),
    };
    match outcome {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => fail(e.to_string()),
        Err(e) => fail(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Cat, need};

    const NOW: f64 = 1_800_000_000.0;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state.json"));
        (dir, store)
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-6 * b.abs().max(1e-12) + 1e-12
    }

    fn f(v: &Value) -> f64 {
        v.as_f64().unwrap()
    }

    #[test]
    fn put_in_bowl_does_not_eat() {
        let mut c = Cat::new(Some("測試"), NOW);
        let belly = c.belly;
        let msg = c.put_in_bowl(food("dry").unwrap(), 10.0).unwrap();
        assert!(msg.contains("10 克乾糧"));
        assert!(c.bowl_g == 10.0 && approx(c.bowl_kcal, 38.0));
        assert_eq!(c.belly, belly);
    }

    #[test]
    fn eat_from_bowl_bite_by_bite_matches_eating_at_once() {
        let mut a = Cat::new(Some("一口一口"), NOW);
        let mut b = Cat::new(Some("一次吃完"), NOW);
        for c in [&mut a, &mut b] {
            c.put_in_bowl(food("wet").unwrap(), 40.0).unwrap();
        }
        let msgs: Vec<Option<String>> = (0..20).map(|_| a.eat_from_bowl(3.0, NOW)).collect();
        b.finish_bowl(NOW);
        assert!(approx(a.belly, b.belly));
        assert!(approx(a.w, b.w));
        let done: Vec<String> = msgs.into_iter().flatten().collect();
        assert_eq!(done, ["一口一口 吃了 40 克（40 kcal）"]);
        assert_eq!(a.log.last().unwrap().1, "吃了 40 克（40 kcal）");
        assert!(a.meal_g == 0.0 && a.meal_kcal == 0.0);
    }

    #[test]
    fn eat_from_bowl_overfull_meal() {
        let mut c = Cat::new(Some("測試"), NOW);
        c.belly = need(c.w) * 1.5 - 12.0;
        c.put_in_bowl(food("dry").unwrap(), 20.0).unwrap();
        assert!(c.eat_from_bowl(2.0, NOW).is_none() && !c.dead);
        assert!(c.eat_from_bowl(2.0, NOW).unwrap().contains("死亡"));
        assert!(c.bowl_g == 0.0 && c.bowl_kcal == 0.0 && c.meal_g == 0.0 && c.meal_kcal == 0.0);
        assert!(c.finish_bowl(NOW).is_none());
        assert_eq!(c.log.len(), 2);
    }

    #[test]
    fn eat_from_empty_bowl() {
        let mut c = Cat::new(Some("測試"), NOW);
        assert!(c.eat_from_bowl(5.0, NOW).is_none());
    }

    #[test]
    fn advance() {
        let mut c = Cat::new(Some("測試"), NOW);
        let born = c.born;
        assert_eq!(c.advance(2.0, NOW).unwrap(), "快轉 2 小時。");
        assert_eq!(c.born, born - 7200.0);
    }

    #[test]
    fn meal_survives_save_and_load() {
        let mut c = Cat::new(Some("測試"), NOW);
        c.put_in_bowl(food("dry").unwrap(), 10.0).unwrap();
        c.eat_from_bowl(4.0, NOW);
        let d = Cat::from_value(&c.to_value(), NOW);
        assert!(approx(d.meal_g, 4.0) && approx(d.bowl_g, 6.0));
    }

    #[test]
    fn fatal_feed_persists_until_explicit_rebirth() {
        let (_d, store) = store();
        run(&json!({"op": "adopt"}), &store, Some(NOW));
        let fed = run(&json!({"op": "feed", "food": "wet", "grams": 200}), &store, Some(NOW));
        let pct = f(&fed["cat"]["belly_pct"]);
        assert!(100.0 < pct && pct < 150.0);
        assert_eq!(f(&fed["cat"]["weight_kg"]), 4.0);

        let capped = run(&json!({"op": "feed", "food": "wet", "grams": 200}), &store, Some(NOW));
        assert_eq!(f(&capped["cat"]["belly_pct"]), 150.0);
        let st = run(&json!({"op": "line"}), &store, Some(NOW));
        let message = st["message"].as_str().unwrap();
        assert!(message.contains("肚子150%"));
        assert!(capped["cat"]["dead"].as_bool().unwrap() && message.contains("死亡"));
        let later = NOW + 3.0 * 86400.0;
        for op in ["feed", "pet", "play", "adopt", "advance"] {
            let result = run(&json!({"op": op, "hours": 6}), &store, Some(later));
            assert!(!result["ok"].as_bool().unwrap() && result["error"].as_str().unwrap().contains("重生"));
        }
        assert_eq!(run(&json!({"op": "status"}), &Store::new(&store.path), Some(later))["cat"], capped["cat"]);
        let rebirth = run(&json!({"op": "rebirth"}), &store, Some(later));
        let reborn = &rebirth["cat"];
        assert!(!reborn["dead"].as_bool().unwrap() && f(&reborn["belly_pct"]) == 33.3);
        assert_eq!(reborn["name"], capped["cat"]["name"]);
        assert_eq!(f(&reborn["age_days"]), 0.0);
        let logs = run(&json!({"op": "log"}), &store, Some(later))["log"].as_array().unwrap().clone();
        let last: Vec<&Value> = logs[logs.len() - 2..].iter().map(|e| &e["message"]).collect();
        assert_eq!(last, [&capped["message"], &rebirth["message"]]);
        assert!(run(&json!({"op": "feed"}), &store, Some(later))["ok"].as_bool().unwrap());
    }

    #[test]
    fn old_save_at_capacity_stays_dead_after_time_passes() {
        let (_d, store) = store();
        let mut old = Cat::new(Some("小黑"), NOW).to_value();
        let w = f(&old["w"]);
        old.as_object_mut().unwrap().remove("dead");
        old["belly"] = json!(1.5 * need(w));
        std::fs::write(&store.path, old.to_string()).unwrap();
        assert!(run(&json!({"op": "status"}), &store, Some(NOW + 86400.0))["cat"]["dead"].as_bool().unwrap());
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&store.path).unwrap()).unwrap();
        assert!(saved["dead"].as_bool().unwrap());
        assert_eq!(run(&json!({"op": "log"}), &store, Some(NOW + 86400.0))["log"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn offline_starvation_is_saved_on_first_access() {
        for op in ["line", "feed"] {
            let (_d, store) = store();
            let mut old = Cat::new(Some("小黑"), NOW).to_value();
            old.as_object_mut().unwrap().remove("empty_seconds");
            std::fs::write(&store.path, old.to_string()).unwrap();
            let later = NOW + 3.0 * 86400.0;
            let result = run(&json!({"op": op}), &store, Some(later));
            assert_eq!(result["ok"].as_bool().unwrap(), op == "line");
            let saved = store.load(Some(later)).unwrap();
            assert!(saved.dead && saved.t == NOW + 32.0 * 3600.0);
            let l = run(&json!({"op": "line"}), &store, Some(later));
            assert!(l["message"].as_str().unwrap().contains("肚子0%") && f(&l["cat"]["belly_pct"]) == 0.0);
            assert!(l["cat"]["last_log"].as_str().unwrap().contains("飢餓而死亡"));
            assert_eq!(saved.log.len(), 2);
            run(&json!({"op": "rebirth"}), &store, Some(later));
            let c = store.load(Some(later)).unwrap();
            assert!(!c.dead && c.empty_seconds == 0.0);
        }
    }

    #[test]
    fn fast_forward_continues_saved_starvation_timer() {
        let (_d, store) = store();
        let c = run(&json!({"op": "advance", "hours": 30}), &store, Some(NOW))["cat"].clone();
        assert!(f(&c["belly_pct"]) == 0.0 && !c["dead"].as_bool().unwrap());
        let reopened = Store::new(&store.path);
        assert!(!run(&json!({"op": "status"}), &reopened, Some(NOW + 3599.0))["cat"]["dead"].as_bool().unwrap());
        let dead = run(&json!({"op": "advance", "hours": 10}), &reopened, Some(NOW + 3600.0))["cat"].clone();
        assert!(dead["dead"].as_bool().unwrap());
        assert_eq!(f(&dead["age_days"]), round_to(32.0 / 24.0, 2));
    }

    #[test]
    fn status_fields() {
        let (_d, store) = store();
        let r = run(&json!({"op": "status"}), &store, Some(NOW));
        assert!(r["ok"].as_bool().unwrap());
        let cat = &r["cat"];
        for k in [
            "name",
            "mood",
            "face",
            "bcs",
            "body",
            "belly_hours",
            "need_dry_g",
            "need_formula",
            "last_log",
            "bowl_g",
        ] {
            assert!(cat.get(k).is_some(), "{k}");
        }
        assert_eq!(cat["body"], "理想");
        assert_eq!(cat["need_formula"], "70 × 4.00^0.75 × 1.2 = 238 kcal");
    }

    #[test]
    fn rebirth_traits_control_burn_and_feeding() {
        for (rate, multiplier, appetite, meal_gain) in [(0, 0.5, 100, 20.0), (50, 1.0, 1, 59.6), (73, 1.23, 50, 40.0), (100, 1.5, 73, 30.8)] {
            let (_d, store) = store();
            run(&json!({"op": "adopt"}), &store, Some(NOW));
            store
                .edit(Some(NOW), false, |c| {
                    c.hunger_rate = rate;
                    c.appetite = appetite;
                    Ok::<_, CatError>(())
                })
                .unwrap()
                .unwrap();
            let reborn = run(&json!({"op": "status"}), &store, Some(NOW))["cat"].clone();
            let burn = need(f(&reborn["weight_kg"])) * multiplier;
            assert_eq!(f(&reborn["need_kcal"]), round_to(burn, 1));
            assert_eq!(f(&reborn["belly_hours"]), round_to(8.0 / multiplier, 1));
            assert_eq!(reborn["need_dry_g"].as_i64().unwrap() as f64, fmt::round_int(burn / (meal_gain / 40.0) / 3.8));
            let reopened = Store::new(&store.path);
            assert_eq!(reopened.load(None).unwrap().hunger_rate, rate);
            let later = run(&json!({"op": "advance", "hours": 1}), &reopened, Some(NOW + 3600.0))["cat"].clone();
            assert_eq!(later["hunger_rate"].as_i64().unwrap(), rate);
            let belly = need(4.0) / 3.0 - burn * 2.0 / 24.0;
            assert_eq!(f(&later["belly_kcal"]), round_to(belly, 1));
            let fed = run(&json!({"op": "feed", "food": "wet", "grams": 40}), &reopened, Some(NOW + 3600.0))["cat"].clone();
            assert_eq!(f(&fed["belly_kcal"]), round_to(belly + meal_gain, 1));
            assert_eq!(f(&fed["fed_today_kcal"]), 40.0);
        }
    }

    #[test]
    fn rebirth_rolls_traits_in_range() {
        let (_d, store) = store();
        for _ in 0..20 {
            let r = run(&json!({"op": "rebirth"}), &store, Some(NOW));
            let rate = r["cat"]["hunger_rate"].as_i64().unwrap();
            let appetite = r["cat"]["appetite"].as_i64().unwrap();
            assert!((0..=100).contains(&rate) && (1..=100).contains(&appetite));
            assert!(r["message"].as_str().unwrap().contains(&format!("食慾為 {appetite} / 100")));
        }
    }

    #[test]
    fn leftover_bowl_is_eaten_on_next_load() {
        let (_d, store) = store();
        let mut d = Cat::new(Some("測試"), NOW).to_value();
        d["bowl_g"] = json!(10);
        d["bowl_kcal"] = json!(38);
        std::fs::write(&store.path, d.to_string()).unwrap();
        let r = run(&json!({"op": "status"}), &store, Some(NOW + 60.0));
        assert_eq!(f(&r["cat"]["bowl_g"]), 0.0);
        assert!(r["cat"]["last_log"].as_str().unwrap().ends_with("吃了 10 克（38 kcal）"));
        assert_eq!(store.load(None).unwrap().bowl_g, 0.0);
    }

    #[test]
    fn queries_and_actions_preserve_broken_save() {
        for raw in [&b"{\"name\":"[..], b"{}", b"{\"w\":-1}", b"\xff"] {
            let (_d, store) = store();
            std::fs::write(&store.path, raw).unwrap();
            for op in ["line", "status", "feed"] {
                let r = run(&json!({"op": op}), &store, None);
                assert!(r["error"].as_str().unwrap().contains("無法讀取貓咪存檔"));
                assert_eq!(std::fs::read(&store.path).unwrap(), raw);
            }
        }
    }

    #[test]
    fn queries_advance_time_without_rewriting_state() {
        let (_d, store) = store();
        let first = run(&json!({"op": "line"}), &store, Some(NOW))["cat"].clone();
        let original = std::fs::read(&store.path).unwrap();
        let modified = std::fs::metadata(&store.path).unwrap().modified().unwrap();
        for op in ["line", "status", "log"] {
            let later = run(&json!({"op": op}), &store, Some(NOW + 3600.0))["cat"].clone();
            assert!(f(&later["belly_kcal"]) < f(&first["belly_kcal"]));
            assert_eq!(std::fs::read(&store.path).unwrap(), original);
            assert_eq!(std::fs::metadata(&store.path).unwrap().modified().unwrap(), modified);
        }
    }

    #[test]
    fn log_limit_is_an_integer_between_one_and_sixty() {
        let (_d, store) = store();
        for invalid in [json!("0.5"), json!(1.5), json!(0), json!(61), json!(true)] {
            let r = run(&json!({"op": "log", "limit": invalid}), &store, None);
            assert!(r["error"].as_str().unwrap().contains("1～60 的整數"));
        }
        run(&json!({"op": "feed"}), &store, None);
        assert_eq!(run(&json!({"op": "log", "limit": "1"}), &store, None)["log"].as_array().unwrap().len(), 1);
        assert_eq!(run(&json!({"op": "log", "limit": 60}), &store, None)["log"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn errors() {
        let (_d, store) = store();
        assert_eq!(run(&json!({"op": "nope"}), &store, None)["error"], "不認得的操作：nope");
        assert!(
            run(&json!({"op": "feed", "food": "pizza"}), &store, None)["error"]
                .as_str()
                .unwrap()
                .contains("沒有這種食物")
        );
        assert!(!run(&json!({"op": "feed", "grams": -3}), &store, None)["ok"].as_bool().unwrap());
        assert!(!run(&json!({"op": "rename", "name": "  "}), &store, None)["ok"].as_bool().unwrap());
    }

    #[test]
    fn play_when_starving() {
        let (_d, store) = store();
        store
            .edit(Some(NOW), false, |c| {
                c.belly = 0.0;
                Ok::<_, CatError>(())
            })
            .unwrap()
            .unwrap();
        let r = run(&json!({"op": "play"}), &store, Some(NOW));
        assert!(!r["ok"].as_bool().unwrap() && r["error"].as_str().unwrap().contains("餓到不想玩"));
    }

    #[test]
    fn line_format() {
        let (_d, store) = store();
        let r = run(&json!({"op": "line"}), &store, Some(NOW));
        assert!(r["message"].as_str().unwrap().ends_with("4.00kg 肚子33%"));
    }
}
