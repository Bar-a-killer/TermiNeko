//! 貓的模型：營養、心情、紀錄的所有計算都在這裡。
//!
//! 每日需求 = 70 × 體重^0.75 × 1.2（結紮成貓），體重每變化 1 kg ≈ 7000 kcal。
//! 所有跟時間有關的函式都吃一個 `now`（Unix 秒），方便測試和模擬。

use chrono::{Local, TimeZone};
use rand::{Rng, SeedableRng};
use serde_json::{Map, Value, json};

use crate::fmt;

pub const KCAL_PER_KG: f64 = 7000.0; // 體重每變化 1 kg 約等於 7000 kcal
pub const BELLY_CAPACITY: f64 = 1.5; // 肚子最多存每日需求的 150%
pub const LOW_SATIETY: f64 = 0.30; // 飽食度低於這個比例時開始減重
pub const SURPLUS_STORAGE_RATE: f64 = 1.10; // 過飽時每消耗 1 kcal，同時儲存 1.1 kcal
pub const FACTOR: f64 = 1.2; // 結紮成貓
pub const IDEAL: f64 = 4.0; // 理想體重（kg）
pub const FLOOR: f64 = IDEAL * 0.72; // 體重下限
pub const STARVATION_SECONDS: f64 = 24.0 * 3600.0; // 飽食度連續歸零多久會死亡
pub const LOG_LIMIT: usize = 60; // 存檔時只保留最近幾筆紀錄
pub const DEFAULT_NAME: &str = "TCSG12"; // 新領養的貓沒取名時叫這個

/// 體重 w 公斤的貓一天需要多少 kcal。
pub fn need(w: f64) -> f64 {
    70.0 * w.powf(0.75) * FACTOR
}

pub fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn local(now: f64) -> chrono::DateTime<Local> {
    let secs = now.floor();
    let nanos = ((now - secs) * 1e9) as u32;
    Local
        .timestamp_opt(secs as i64, nanos.min(999_999_999))
        .single()
        .unwrap_or_else(|| Local.timestamp_opt(0, 0).unwrap())
}

pub fn stamp(now: f64) -> String {
    local(now).format("%m-%d %H:%M").to_string()
}

pub fn date_of(now: f64) -> String {
    local(now).format("%Y-%m-%d").to_string()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Food {
    pub key: &'static str,
    pub label: &'static str,
    pub kcal_per_kg: f64,
    pub default_g: f64, // 沒指定份量時給多少克
    pub joy: f64,       // 給的時候額外加多少心情
}

pub const FOODS: [Food; 3] = [
    Food {
        key: "dry",
        label: "乾糧",
        kcal_per_kg: 3800.0,
        default_g: 10.0,
        joy: 0.0,
    },
    Food {
        key: "wet",
        label: "濕食",
        kcal_per_kg: 1000.0,
        default_g: 40.0,
        joy: 0.0,
    },
    Food {
        key: "treat",
        label: "零食",
        kcal_per_kg: 3750.0,
        default_g: 4.0,
        joy: 10.0,
    },
];

pub fn food(key: &str) -> Option<&'static Food> {
    FOODS.iter().find(|f| f.key == key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Dead,
    Starving,
    Hungry,
    Full,
    Bored,
    Happy,
    Ok,
}

impl Mood {
    pub fn value(self) -> &'static str {
        match self {
            Mood::Dead => "dead",
            Mood::Starving => "starving",
            Mood::Hungry => "hungry",
            Mood::Full => "full",
            Mood::Bored => "bored",
            Mood::Happy => "happy",
            Mood::Ok => "ok",
        }
    }

    pub fn face(self) -> &'static str {
        match self {
            Mood::Dead => "",
            Mood::Starving => ">.<",
            Mood::Hungry => ";.;",
            Mood::Full => "-.-",
            Mood::Bored => "-_-",
            Mood::Happy => "^.^",
            Mood::Ok => "o.o",
        }
    }
}

/// 操作被拒絕：貓已死亡，或參數、狀態不允許。
#[derive(Debug, Clone, PartialEq)]
pub enum CatError {
    /// 這個操作需要等貓重生。
    Dead(String),
    Invalid(String),
}

impl std::fmt::Display for CatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CatError::Dead(m) | CatError::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for CatError {}

#[derive(Debug, Clone, PartialEq)]
pub struct Cat {
    pub name: String,
    pub w: f64,         // 體重（kg）
    pub belly: f64,     // 肚子裡還有多少 kcal
    pub joy: f64,       // 心情 0–100
    pub born: f64,      // 領養時間（Unix 秒）
    pub t: f64,         // 上次計算到的時間
    pub fed_today: f64, // 今天吃了多少 kcal
    pub day: String,    // fed_today 是哪一天的
    pub log: Vec<(String, String)>,
    pub bowl_g: f64,
    pub bowl_kcal: f64,
    // 正在吃的這一餐（分幾口吃時，吃完碗才結算成一筆紀錄）
    pub meal_g: f64,
    pub meal_kcal: f64,
    pub dead: bool,
    pub hunger_rate: i64,   // 0–100，每次重生重新抽取，50 為原本的消耗速度
    pub appetite: i64,      // 1–100，50 點時每口食物增加原本的飽食度
    pub empty_seconds: f64, // 飽食度連續為零的秒數
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

impl Cat {
    // ───────── 建立與存讀 ─────────

    pub fn new(name: Option<&str>, now: f64) -> Cat {
        let name = match name {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => DEFAULT_NAME.to_string(),
        };
        let mut c = Cat {
            name,
            w: IDEAL,
            belly: need(IDEAL) / 3.0,
            joy: 70.0,
            born: now,
            t: now,
            fed_today: 0.0,
            day: date_of(now),
            log: Vec::new(),
            bowl_g: 0.0,
            bowl_kcal: 0.0,
            meal_g: 0.0,
            meal_kcal: 0.0,
            dead: false,
            hunger_rate: 50,
            appetite: 50,
            empty_seconds: 0.0,
        };
        let msg = format!("領養了 {}", c.name);
        c.note(&msg, now);
        c
    }

    /// 讀 state.json 的內容；格式壞掉或沒有體重就重新領養。
    pub fn from_value(d: &Value, now: f64) -> Cat {
        let Some(obj) = d.as_object() else {
            return Cat::new(None, now);
        };
        match number(obj.get("w")) {
            Some(w) if w > 0.0 => {}
            _ => return Cat::new(None, now),
        }
        let f = |k: &str, default: f64| match number(obj.get(k)) {
            Some(x) if x.is_finite() => x,
            _ => default,
        };
        let s = |k: &str, default: String| match obj.get(k) {
            Some(Value::String(x)) => x.clone(),
            _ => default,
        };
        let mut log = Vec::new();
        if let Some(Value::Array(entries)) = obj.get("log") {
            for e in entries {
                if let Value::Array(e) = e
                    && e.len() >= 2
                    && let (Value::String(a), Value::String(b)) = (&e[0], &e[1])
                {
                    log.push((a.clone(), b.clone()));
                }
            }
        }
        let mut cat = Cat {
            name: s("name", DEFAULT_NAME.into()),
            w: f("w", IDEAL),
            belly: f("belly", 0.0).max(0.0),
            joy: f("joy", 50.0).clamp(0.0, 100.0),
            born: f("born", now),
            t: f("t", now),
            fed_today: f("fed_today", 0.0),
            day: s("day", date_of(now)),
            log,
            bowl_g: f("bowl_g", 0.0).max(0.0),
            bowl_kcal: f("bowl_kcal", 0.0).max(0.0),
            meal_g: f("meal_g", 0.0).max(0.0),
            meal_kcal: f("meal_kcal", 0.0).max(0.0),
            dead: obj.get("dead") == Some(&Value::Bool(true)),
            hunger_rate: f("hunger_rate", 50.0).clamp(0.0, 100.0).trunc() as i64,
            appetite: f("appetite", 50.0).clamp(1.0, 100.0).trunc() as i64,
            empty_seconds: f("empty_seconds", 0.0).clamp(0.0, STARVATION_SECONDS),
        };
        if !cat.dead && cat.belly >= BELLY_CAPACITY * need(cat.w) {
            let t = cat.t;
            cat.die(t);
        }
        cat
    }

    pub fn to_value(&self) -> Value {
        let start = self.log.len().saturating_sub(LOG_LIMIT);
        let log: Vec<Value> = self.log[start..].iter().map(|(a, b)| json!([a, b])).collect();
        let mut m = Map::new();
        m.insert("name".into(), json!(self.name));
        m.insert("w".into(), json!(self.w));
        m.insert("belly".into(), json!(self.belly));
        m.insert("joy".into(), json!(self.joy));
        m.insert("born".into(), json!(self.born));
        m.insert("t".into(), json!(self.t));
        m.insert("fed_today".into(), json!(self.fed_today));
        m.insert("day".into(), json!(self.day));
        m.insert("bowl_g".into(), json!(self.bowl_g));
        m.insert("bowl_kcal".into(), json!(self.bowl_kcal));
        m.insert("meal_g".into(), json!(self.meal_g));
        m.insert("meal_kcal".into(), json!(self.meal_kcal));
        m.insert("dead".into(), json!(self.dead));
        m.insert("hunger_rate".into(), json!(self.hunger_rate));
        m.insert("appetite".into(), json!(self.appetite));
        m.insert("empty_seconds".into(), json!(self.empty_seconds));
        m.insert("log".into(), Value::Array(log));
        Value::Object(m)
    }

    // ───────── 規則 ─────────

    pub fn burn_multiplier(&self) -> f64 {
        (50 + self.hunger_rate) as f64 / 100.0
    }

    pub fn satiety_multiplier(&self) -> f64 {
        (150 - self.appetite) as f64 / 100.0
    }

    pub fn note(&mut self, msg: &str, now: f64) {
        self.log.push((stamp(now), msg.to_string()));
    }

    /// 經過 dt 秒，依飽食度增減體重，並更新熱量與心情。
    pub fn pass_time(&mut self, dt: f64, now: f64, fast_forward: bool) {
        if self.dead {
            return;
        }
        let mut n = now;
        let daily_need = need(self.w);
        let daily_burn = daily_need * self.burn_multiplier();
        let burned = daily_burn * (dt / 86400.0);
        let surplus = self.belly - daily_need;
        if surplus > 0.0 && burned > 0.0 {
            let storage_share = SURPLUS_STORAGE_RATE / (1.0 + SURPLUS_STORAGE_RATE);
            let mut stored = (burned * SURPLUS_STORAGE_RATE).min(surplus * storage_share);
            // 增重也會提高每日需求，預留這部分熱量給 100% 的門檻。
            let extra_need = need(self.w + stored / KCAL_PER_KG) - daily_need;
            stored = stored.min((surplus - extra_need).max(0.0) * storage_share);
            self.w += stored / KCAL_PER_KG;
            self.belly -= stored;
        }
        // 一次更新可能跨過 30%、肚子歸零和死亡三個時間點。
        let need_before_loss = need(self.w);
        let seconds_to_low = ((self.belly - LOW_SATIETY * need_before_loss) / daily_burn * 86400.0).max(0.0);
        let seconds_to_empty = self.belly / daily_burn * 86400.0;
        let seconds_to_death = seconds_to_empty + (STARVATION_SECONDS - self.empty_seconds);
        let elapsed = dt.min(seconds_to_death);
        if elapsed >= seconds_to_empty {
            let empty = elapsed - seconds_to_empty;
            self.empty_seconds += empty;
            self.belly = 0.0;
        } else {
            self.belly = (self.belly - burned).max(0.0);
        }
        let low_seconds = (elapsed - seconds_to_low).max(0.0);
        self.w = FLOOR.max(self.w - daily_burn * (low_seconds / 86400.0) / KCAL_PER_KG);
        if low_seconds != 0.0 && self.belly != 0.0 {
            // 飽食度以目前體重的需求為基準，減重時保留剩餘比例和歸零時間。
            self.belly *= need(self.w) / need_before_loss;
        }

        if fast_forward {
            self.born -= elapsed;
        } else {
            n -= dt - elapsed;
        }
        let d = date_of(n);
        if d != self.day {
            self.day = d;
            self.fed_today = 0.0;
        }
        self.joy = (self.joy - 1.5 * elapsed / 3600.0).max(0.0);
        // 以微秒精度判斷，避免分次更新的浮點誤差讓死亡延到下一次更新。
        if fmt::round_to(seconds_to_death - dt, 6) <= 0.0 {
            self.empty_seconds = STARVATION_SECONDS;
            self.die(n);
        }
    }

    /// 把真實時間算進去（上次計算到現在）。
    pub fn tick(&mut self, now: f64) {
        if self.dead || now <= self.t {
            return;
        }
        let dt = now - self.t;
        self.t = now;
        self.pass_time(dt, now, false);
    }

    pub fn require_alive(&self) -> Result<(), CatError> {
        if self.dead {
            return Err(CatError::Dead(format!("{} 已死亡，請先讓貓咪重生。", self.name)));
        }
        Ok(())
    }

    fn die(&mut self, now: f64) {
        self.dead = true;
        self.t = now;
        self.bowl_g = 0.0;
        self.bowl_kcal = 0.0;
        self.meal_g = 0.0;
        self.meal_kcal = 0.0;
        if self.belly == 0.0 {
            let msg = format!("{} 飽食度連續 24 小時為 0%，因飢餓而死亡。", self.name);
            self.note(&msg, now);
        } else {
            self.belly = BELLY_CAPACITY * need(self.w);
            let msg = format!("{} 飽食度達到 150%，因吃太撐而死亡。", self.name);
            self.note(&msg, now);
        }
    }

    /// 吃到容量上限時死亡，回傳這一口超出容量的 kcal。
    pub fn eat(&mut self, kcal: f64, now: f64) -> Result<f64, CatError> {
        self.require_alive()?;
        let capacity = BELLY_CAPACITY * need(self.w);
        let multiplier = self.satiety_multiplier();
        let consumed = kcal.min((capacity - self.belly).max(0.0) / multiplier);
        self.fed_today += consumed;
        self.belly += kcal * multiplier;
        if self.belly > 0.0 {
            self.empty_seconds = 0.0;
        }
        if self.belly >= capacity {
            self.die(now);
        }
        Ok(kcal - consumed)
    }

    /// 放食物進碗裡（還沒吃）。零食會讓牠馬上開心一點。
    pub fn put_in_bowl(&mut self, food: &Food, grams: f64) -> Result<String, CatError> {
        self.require_alive()?;
        let kcal = grams * food.kcal_per_kg / 1000.0;
        self.joy = (self.joy + food.joy).min(100.0);
        self.bowl_g += grams;
        self.bowl_kcal += kcal;
        Ok(format!("碗裡加了 {grams:.0} 克{}（{kcal:.0} kcal）", food.label))
    }

    /// 從碗裡吃 grams 克（可以分幾口吃）。吃完或達到死亡門檻時回傳訊息。
    pub fn eat_from_bowl(&mut self, grams: f64, now: f64) -> Option<String> {
        if self.dead || (self.bowl_g <= 0.0 && self.bowl_kcal <= 0.0) {
            return None;
        }
        let mut g = grams.max(0.0).min(self.bowl_g);
        let mut k = if self.bowl_g > 0.0 {
            self.bowl_kcal * g / self.bowl_g
        } else {
            self.bowl_kcal
        };
        self.bowl_g -= g;
        self.bowl_kcal -= k;
        if self.bowl_g < 0.05 {
            // 碗底剩的一點點一起吃掉
            g += self.bowl_g;
            k += self.bowl_kcal;
            self.bowl_g = 0.0;
            self.bowl_kcal = 0.0;
        }
        let _ = self.eat(k, now);
        if self.dead {
            return self.log.last().map(|e| e.1.clone());
        }
        self.meal_g += g;
        self.meal_kcal += k;
        if self.bowl_g > 0.0 {
            return None;
        }
        let (g, k) = (self.meal_g, self.meal_kcal);
        self.meal_g = 0.0;
        self.meal_kcal = 0.0;
        let msg = format!("吃了 {g:.0} 克（{k:.0} kcal）");
        self.joy = (self.joy + 6.0).min(100.0);
        self.note(&msg, now);
        Some(format!("{} {msg}", self.name))
    }

    /// 把碗裡的東西一次吃完，寫一筆紀錄，回傳訊息；碗是空的就回傳 None。
    pub fn finish_bowl(&mut self, now: f64) -> Option<String> {
        self.eat_from_bowl(self.bowl_g, now)
    }

    /// 放食物進碗裡，貓馬上吃完。
    pub fn feed(&mut self, food: &Food, grams: f64, now: f64) -> Result<String, CatError> {
        self.put_in_bowl(food, grams)?;
        Ok(self.finish_bowl(now).unwrap_or_default())
    }

    pub fn pet(&mut self) -> Result<String, CatError> {
        self.require_alive()?;
        self.joy = (self.joy + 3.0).min(100.0);
        Ok(format!("你摸了摸 {}。", self.name))
    }

    /// 丟球。餓壞了不玩。
    pub fn play(&mut self, now: f64) -> Result<String, CatError> {
        self.require_alive()?;
        if self.belly <= 0.0 {
            return Err(CatError::Invalid(format!("{} 餓到不想玩。先餵牠。", self.name)));
        }
        self.joy = (self.joy + 18.0).min(100.0);
        self.belly = (self.belly - 6.0).max(0.0);
        self.note("玩了球", now);
        Ok(format!("{} 抓到球了！（消耗 6 kcal）", self.name))
    }

    /// 快轉時間（測試用）：年齡也跟著加。
    pub fn advance(&mut self, hours: f64, now: f64) -> Result<String, CatError> {
        self.require_alive()?;
        let dt = hours * 3600.0;
        self.pass_time(dt, now, true);
        if self.dead {
            return Ok(self.log.last().map(|e| e.1.clone()).unwrap_or_default());
        }
        Ok(format!("快轉 {} 小時。", fmt::g(hours)))
    }

    pub fn rename(&mut self, name: &str, now: f64) -> Result<String, CatError> {
        let n: String = name.trim().chars().take(12).collect();
        if n.is_empty() {
            return Err(CatError::Invalid("名字不能是空的".into()));
        }
        let msg = format!("{} 改名叫 {n}", self.name);
        self.note(&msg, now);
        self.name = n;
        Ok(msg)
    }

    pub fn rebirth(&mut self, now: f64) -> String {
        let mut rng = rand::thread_rng();
        let mut new = Cat::new(Some(&self.name), now);
        new.hunger_rate = rng.gen_range(0..=100);
        new.appetite = rng.gen_range(1..=100);
        new.log = std::mem::take(&mut self.log);
        let msg = format!("{} 重生了！飢餓消耗度為 {} / 100，食慾為 {} / 100。", self.name, new.hunger_rate, new.appetite);
        new.note(&msg, now);
        *self = new;
        msg
    }

    // ───────── 狀態 ─────────

    /// 體態分數 1–9，5 是理想；每偏離理想體重 10% 差一級。
    pub fn bcs(&self) -> i64 {
        bcs_of(self.w)
    }

    /// 心情只看肚子和陪伴；睡不睡覺由畫面那邊決定。
    pub fn mood(&self) -> Mood {
        if self.dead {
            return Mood::Dead;
        }
        let n = need(self.w);
        if self.belly <= 0.0 {
            Mood::Starving
        } else if self.belly < n * 0.08 {
            Mood::Hungry
        } else if self.belly > n * 0.9 {
            Mood::Full
        } else if self.joy < 25.0 {
            Mood::Bored
        } else if self.joy > 60.0 {
            Mood::Happy
        } else {
            Mood::Ok
        }
    }

    pub fn face(&self) -> &'static str {
        self.mood().face()
    }
}

pub fn bcs_of(w: f64) -> i64 {
    (fmt::round_int(5.0 + (w / IDEAL - 1.0) / 0.1) as i64).clamp(1, 9)
}

// ───────── 模擬（不碰存檔） ─────────

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SimPoint {
    pub day: i64,
    pub w: f64,
    pub bcs: i64,
    pub need: f64,
    pub dead: bool,
}

/// 用同一套規則跑 days 天，回傳每天結束時的體重。
///
/// jitter：每餐份量隨機上下浮動的比例（0.1 = ±10%），模擬挑食或偷吃。
pub fn simulate(start_w: f64, daily_kcal: f64, days: i64, meals_per_day: i64, jitter: f64, seed: Option<u64>) -> Vec<SimPoint> {
    let mut rng = match seed {
        Some(s) => rand::rngs::StdRng::seed_from_u64(s),
        None => rand::rngs::StdRng::from_entropy(),
    };
    let mut c = Cat {
        name: "sim".into(),
        w: start_w,
        belly: need(start_w) / 3.0,
        joy: 70.0,
        born: 0.0,
        t: 0.0,
        fed_today: 0.0,
        day: "sim".into(),
        log: Vec::new(),
        bowl_g: 0.0,
        bowl_kcal: 0.0,
        meal_g: 0.0,
        meal_kcal: 0.0,
        dead: false,
        hunger_rate: 50,
        appetite: 50,
        empty_seconds: 0.0,
    };
    let gap = 86400.0 / meals_per_day as f64;
    let point = |d: i64, c: &Cat| SimPoint {
        day: d,
        w: fmt::round_to(c.w, 4),
        bcs: c.bcs(),
        need: fmt::round_to(need(c.w), 1),
        dead: c.dead,
    };
    let mut out = vec![point(0, &c)];
    for d in 1..=days {
        for meal in 1..=meals_per_day {
            let meal_time = (d - 1) as f64 * 86400.0 + meal as f64 * gap;
            c.pass_time(gap, meal_time, false);
            if c.dead {
                break;
            }
            let mut portion = daily_kcal / meals_per_day as f64;
            if jitter != 0.0 {
                portion *= 1.0 + rng.gen_range(-jitter..=jitter);
            }
            let _ = c.eat(portion, meal_time);
        }
        out.push(point(d, &c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000.0;

    fn cat() -> Cat {
        Cat::new(Some("測試"), NOW)
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-6 * b.abs().max(1e-12) + 1e-12
    }

    fn wet() -> &'static Food {
        food("wet").unwrap()
    }

    #[test]
    fn need_formula() {
        assert!(approx(need(4.0), 70.0 * 4f64.powf(0.75) * 1.2));
        assert!((need(4.0) - 237.6).abs() <= 0.1);
    }

    #[test]
    fn new_cat_defaults() {
        let c = cat();
        assert_eq!(c.w, IDEAL);
        assert!(approx(c.belly, need(IDEAL) / 3.0));
        assert_eq!(c.log.last().unwrap().1, "領養了 測試");
    }

    #[test]
    fn one_day_without_food_loses_weight() {
        let mut c = cat();
        c.belly = 0.0;
        c.pass_time(86400.0, NOW, false);
        assert!(approx(c.w, IDEAL - need(IDEAL) / KCAL_PER_KG));
    }

    #[test]
    fn weight_has_floor() {
        let mut c = cat();
        c.w = FLOOR;
        c.belly = 0.0;
        c.tick(NOW + 3600.0);
        assert_eq!(c.w, FLOOR);
    }

    #[test]
    fn weight_loss_starts_only_after_crossing_thirty_percent() {
        let daily_need = need(IDEAL);
        let mut c = cat();
        c.belly = daily_need * 0.55;
        c.tick(NOW + 6.0 * 3600.0);
        assert!(approx(c.belly / need(c.w), 0.30));
        assert_eq!(c.w, IDEAL);
        c.tick(NOW + 7.0 * 3600.0);
        assert!(approx(c.w, IDEAL - daily_need / 24.0 / KCAL_PER_KG));
        assert!(c.belly > 0.0 && c.empty_seconds == 0.0);

        let mut offline = cat();
        offline.belly = daily_need * 0.55;
        offline.advance(7.0, NOW).unwrap();
        assert!(approx(offline.w, c.w));
        assert!(approx(offline.belly, c.belly));

        let t = c.t;
        c.feed(wet(), 40.0, t).unwrap();
        let after_meal = c.w;
        c.tick(NOW + 8.0 * 3600.0);
        assert_eq!(c.w, after_meal);
    }

    #[test]
    fn weight_loss_continues_across_empty_belly() {
        let daily_need = need(IDEAL);
        let mut c = cat();
        c.belly = daily_need / 4.0;
        c.tick(NOW + 8.0 * 3600.0);
        assert!(approx(c.w, IDEAL - daily_need / 3.0 / KCAL_PER_KG));
        assert_eq!(c.belly, 0.0);
        assert!(approx(c.empty_seconds, 2.0 * 3600.0));
    }

    #[test]
    fn starvation_starts_when_belly_reaches_zero() {
        for (rate, hours_to_empty) in [(0, 16.0), (50, 8.0), (100, 8.0 / 1.5)] {
            let mut c = cat();
            c.hunger_rate = rate;
            let deadline = NOW + (hours_to_empty + 24.0) * 3600.0;
            c.tick(deadline - 1.0);
            assert_eq!(c.mood(), Mood::Starving);
            c.tick(deadline);
            assert!(c.dead && c.belly == 0.0 && c.t == deadline, "rate {rate}");
        }
    }

    #[test]
    fn only_eating_interrupts_starvation() {
        let mut c = cat();
        c.belly = 0.0;
        c.tick(NOW + 23.0 * 3600.0);
        c.put_in_bowl(wet(), 4.0).unwrap();
        let t = c.t;
        c.eat_from_bowl(0.0, t);
        assert_eq!(c.empty_seconds, 23.0 * 3600.0);
        c.finish_bowl(t);
        c.play(t).unwrap();
        let deadline = c.t + 86400.0;
        c.tick(deadline - 1.0);
        assert_eq!(c.mood(), Mood::Starving);
        c.tick(deadline);
        assert!(c.dead);
    }

    #[test]
    fn frequent_ticks_reach_the_same_starvation_deadline() {
        let mut c = cat();
        for hour in 1..33 {
            c.tick(NOW + hour as f64 * 3600.0);
        }
        assert!(c.dead && c.t == NOW + 32.0 * 3600.0);
    }

    #[test]
    fn simulate_without_food_stops_at_starvation() {
        let points = simulate(IDEAL, 0.0, 3, 3, 0.0, None);
        let dead: Vec<bool> = points.iter().map(|p| p.dead).collect();
        assert_eq!(dead, [false, false, true, true]);
        assert_eq!(points[2].w, points[3].w);
    }

    #[test]
    fn eating_at_or_above_capacity_causes_death() {
        for extra in [0.0, 700.0] {
            let mut c = cat();
            c.belly = 0.0;
            let capacity = need(IDEAL) * 1.5;
            c.eat(capacity - 1.0, NOW).unwrap();
            assert!(!c.dead);
            c.eat(1.0 + extra, NOW).unwrap();
            assert!(c.dead && c.mood() == Mood::Dead);
            assert!(c.w == IDEAL && c.belly == capacity && c.fed_today == capacity);
            assert!(c.log.last().unwrap().1.contains("死亡"));
            let saved = c.to_value();
            c.tick(NOW + 86400.0);
            assert_eq!(c.to_value(), saved);
        }
    }

    #[test]
    fn time_turns_surplus_satiety_into_weight() {
        for satiety in [1.0, 1.25, 1.49] {
            let daily_need = need(IDEAL);
            let mut c = cat();
            c.belly = daily_need * satiety;
            let initial_belly = c.belly;
            c.tick(NOW + 3600.0);
            assert!(c.belly / need(c.w) < satiety);
            let gain = if satiety > 1.0 { 1.10 * daily_need / 24.0 / KCAL_PER_KG } else { 0.0 };
            assert!(approx(c.w, IDEAL + gain));
            assert!(approx(c.belly + (c.w - IDEAL) * KCAL_PER_KG, initial_belly - daily_need / 24.0));
            c.tick(NOW + 10.0 * 3600.0);
            let ratio = c.belly / need(c.w);
            assert!(0.30 < ratio && ratio < 1.0);
            let weight_after_digesting = c.w;
            c.tick(NOW + 11.0 * 3600.0);
            assert_eq!(c.w, weight_after_digesting);
        }
    }

    #[test]
    fn feed_and_message() {
        let mut c = cat();
        c.belly = 0.0;
        let msg = c.feed(wet(), 40.0, NOW).unwrap();
        assert!(msg.contains("40 克（40 kcal）"));
        assert!(c.bowl_g == 0.0 && approx(c.belly, 40.0));
    }

    #[test]
    fn high_appetite_counts_actual_food_eaten_up_to_capacity() {
        let capacity = need(IDEAL) * 1.5;
        let mut c = cat();
        c.appetite = 100;
        c.belly = capacity - 20.0;
        assert_eq!(c.eat(20.0, NOW).unwrap(), 0.0);
        assert!(!c.dead && approx(c.belly, capacity - 10.0));
        assert!(approx(c.eat(30.0, NOW).unwrap(), 10.0));
        assert!(c.dead && c.belly == capacity);
        assert!(approx(c.fed_today, 40.0));
    }

    #[test]
    fn treat_adds_joy() {
        let mut c = cat();
        c.joy = 50.0;
        c.belly = 0.0;
        c.feed(food("treat").unwrap(), 4.0, NOW).unwrap();
        assert!(approx(c.joy, 66.0));
    }

    #[test]
    fn play_refuses_when_starving() {
        let mut c = cat();
        c.belly = 0.0;
        assert!(c.play(NOW).is_err());
    }

    #[test]
    fn bcs() {
        for (w, bcs) in [(4.0, 5), (4.4, 6), (3.6, 4), (10.0, 9), (1.0, 1)] {
            let mut c = cat();
            c.w = w;
            assert_eq!(c.bcs(), bcs, "{w}");
        }
    }

    #[test]
    fn mood() {
        let n = need(IDEAL);
        let with = |belly: f64, joy: f64| {
            let mut c = cat();
            c.belly = belly;
            c.joy = joy;
            c.mood()
        };
        assert_eq!(with(0.0, 70.0), Mood::Starving);
        assert_eq!(with(n * 0.05, 70.0), Mood::Hungry);
        assert_eq!(with(n * 0.95, 70.0), Mood::Full);
        assert_eq!(with(n * 0.5, 10.0), Mood::Bored);
        assert_eq!(with(n * 0.5, 90.0), Mood::Happy);
        assert_eq!(with(n * 0.5, 50.0), Mood::Ok);
    }

    #[test]
    fn roundtrip_dict() {
        let c = cat();
        assert_eq!(Cat::from_value(&c.to_value(), NOW), c);
    }

    #[test]
    fn broken_state_readopts() {
        assert_eq!(Cat::from_value(&json!({"w": -1}), NOW).w, IDEAL);
        assert_eq!(Cat::from_value(&json!({}), NOW).w, IDEAL);
    }

    #[test]
    fn simulate_maintenance_depends_on_time_spent_below_thirty_percent() {
        let spaced = simulate(4.0, need(4.0), 60, 3, 0.0, None);
        let frequent = simulate(4.0, need(4.0), 60, 32, 0.0, None);
        assert!(spaced.last().unwrap().w < 4.0);
        assert!(approx(frequent.last().unwrap().w, 4.0));
    }

    #[test]
    fn simulate_overfeeding_gains() {
        let pts = simulate(4.0, need(4.0) * 1.2, 90, 3, 0.0, None);
        assert!(pts.last().unwrap().w > 4.3);
        assert_eq!(pts.len(), 91);
    }

    #[test]
    fn simulate_seed_is_reproducible() {
        let a = simulate(4.0, 250.0, 10, 3, 0.2, Some(7));
        let b = simulate(4.0, 250.0, 10, 3, 0.2, Some(7));
        assert_eq!(a, b);
    }
}
