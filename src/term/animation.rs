//! Animation timelines, independent of the terminal surface and render rate.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::f64::consts::PI;
use std::path::Path;

use serde_json::{Value, json};

use super::poses::{Anim, EAT_LOW, NODES, Node, Pose, clamp, clamp01, common, key, mix, smooth, special};
use crate::api::core::py_float;

pub fn now() -> f64 {
    if let Ok(v) = std::env::var("NEKO_NOW")
        && let Ok(t) = v.trim().parse::<f64>()
        && t.is_finite()
    {
        return t;
    }
    crate::api::model::unix_now()
}

pub fn seed_at(t: f64, salt: u64) -> u64 {
    let n = t.to_bits() ^ salt;
    let x = n.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03;
    let x = (x ^ (x >> 29)).wrapping_mul(0xBF58476D1CE4E5B9);
    x ^ (x >> 32)
}

pub fn fit_scale(width: f64, scale: f64) -> f64 {
    let low = (width / 160.0).max(0.4);
    if scale.is_finite() { clamp(scale, low, low.max(width / 40.0)) } else { low }
}

pub fn world_width(width: f64, scale: f64) -> f64 {
    clamp((width / scale).floor(), 40.0, 160.0)
}

pub fn bounds(width: f64) -> (f64, f64) {
    if width >= 34.0 {
        (17.0, width - 17.0)
    } else {
        ((width / 2.0).floor(), (width / 2.0).floor())
    }
}

fn half(width: f64) -> f64 {
    (width / 2.0).floor()
}

fn copysign1(x: f64) -> f64 {
    1f64.copysign(x)
}

fn edges(node: Node) -> &'static [(Node, f64)] {
    use Node::*;
    match node {
        Stand => &[(Sit, 0.6), (Loaf, 0.9), (Eat, 0.5), (Crouch, 0.3), (Stretch, 0.6)],
        Sit => &[(Stand, 0.6), (Loaf, 0.7), (Groom, 0.45), (Yawn, 0.45), (Happy, 0.4), (Meow, 0.25)],
        Loaf => &[(Sit, 0.7), (Stand, 0.9), (Sleep, 0.8), (Stretch, 0.7)],
        Sleep => &[(Loaf, 0.8)],
        Eat => &[(Stand, 0.5)],
        Crouch => &[(Stand, 0.3), (Air, 0.2)],
        Air => &[(Crouch, 0.2)],
        Stretch => &[(Stand, 0.6), (Loaf, 0.7)],
        Groom | Yawn | Happy | Meow => &[(Sit, 0.4)],
    }
}

pub fn route(start: Node, goal: Node) -> Vec<(Node, f64)> {
    let mut queue = VecDeque::from([(start, Vec::new())]);
    let mut seen = HashSet::from([start]);
    while let Some((node, path)) = queue.pop_front() {
        if node == goal {
            return path;
        }
        for &(target, duration) in edges(node) {
            if seen.insert(target) {
                let mut next = path.clone();
                next.push((target, duration));
                queue.push_back((target, next));
            }
        }
    }
    unreachable!("every node is reachable")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub duration: f64,
    pub a: Pose,
    pub b: Pose,
    pub node: Node,
    pub x0: f64,
    pub x1: f64,
    pub f0: f64,
    pub f1: f64,
    pub anim: Anim,
    pub lift: f64,
    pub linear: bool,
    pub caption: String,
    pub arc: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub pose: Pose,
    pub core: Pose,
    pub node: Node,
    pub x: f64,
    pub f: f64,
    pub anim: Anim,
    pub caption: String,
    pub lift: f64,
    pub twist: f64,
    pub bowl: Option<(f64, f64)>,
    pub ball: Option<(f64, f64)>,
    pub ball_anchor: Option<(f64, f64)>,
}

impl Frame {
    pub fn new(pose: Pose, node: Node, x: f64, f: f64, anim: Anim) -> Frame {
        Frame {
            pose,
            core: pose,
            node,
            x,
            f,
            anim,
            caption: String::new(),
            lift: 0.0,
            twist: 0.0,
            bowl: None,
            ball: None,
            ball_anchor: None,
        }
    }

    pub fn origin(&self) -> Value {
        json!({"n": self.node.index(), "p": self.core.array().to_vec(), "x": self.x, "f": self.f})
    }
}

pub type Origin = (Pose, Node, f64, f64);

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub pose: Pose,
    pub node: Node,
    pub x: f64,
    pub f: f64,
    pub limits: (f64, f64),
    pub segments: Vec<Segment>,
    pub t: f64,
    pub caption: String,
    pub marks: HashMap<&'static str, f64>,
    pub ball: Option<(f64, f64)>,
    pub bowl: Option<f64>,
    pub catch_x: f64,
}

impl Script {
    pub fn new(width: f64, origin: Option<Origin>) -> Script {
        let (pose, node, x, f) = origin.unwrap_or((key(Node::Sit), Node::Sit, half(width), 1.0));
        Script {
            pose,
            node,
            x,
            f,
            limits: bounds(width),
            segments: Vec::new(),
            t: 0.0,
            caption: "坐著發呆".into(),
            marks: HashMap::new(),
            ball: None,
            bowl: None,
            catch_x: 0.0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_full(&mut self, duration: f64, pose: Pose, node: Node, x: f64, facing: f64, anim: Anim, lift: f64, linear: bool) {
        let duration = duration.max(0.01);
        self.segments.push(Segment {
            start: self.t,
            duration,
            a: self.pose,
            b: pose,
            node,
            x0: self.x,
            x1: x,
            f0: self.f,
            f1: facing,
            anim,
            lift,
            linear,
            caption: self.caption.clone(),
            arc: 0.0,
        });
        self.t += duration;
        self.pose = pose;
        self.node = node;
        self.x = x;
        self.f = facing;
    }

    pub fn push(&mut self, duration: f64, pose: Pose, node: Node, x: f64, facing: f64, anim: Anim) {
        self.push_full(duration, pose, node, x, facing, anim, 0.0, false);
    }

    pub fn go(&mut self, node: Node) {
        for (target, duration) in route(self.node, node) {
            let (x, f) = (self.x, self.f);
            self.push(duration, key(target), target, x, f, Anim::Still);
        }
    }

    pub fn hold(&mut self, duration: f64, anim: Anim) {
        let (pose, node, x, f) = (self.pose, self.node, self.x, self.f);
        self.push(duration, pose, node, x, f, anim);
    }

    pub fn face(&mut self, direction: f64) {
        if (self.f - direction).abs() < 0.01 && direction != 0.0 {
            return;
        }
        if !matches!(self.node, Node::Sit | Node::Stand) {
            self.go(if direction == 0.0 { Node::Sit } else { Node::Stand });
        }
        let (pose, node, x) = (self.pose, self.node, self.x);
        self.push(0.5 + 0.55 * (self.f - direction).abs(), pose, node, x, direction, Anim::Turn);
    }

    pub fn walk(&mut self, x: f64, run: bool) {
        if (self.x - x).abs() < 0.5 {
            return;
        }
        self.go(Node::Stand);
        let direction = copysign1(x - self.x);
        let (speed, anim) = if run { (18.0, Anim::Run) } else { (7.0, Anim::Walk) };
        let (lo, hi) = self.limits;
        let radius = (if run { 3.5f64 } else { 2.6 }).min(if self.f >= 0.0 { hi - self.x } else { self.x - lo });
        if self.f * direction < 0.0 && radius >= 1.2 {
            let back = copysign1(self.f);
            let (pose, node, sx) = (self.pose, self.node, self.x);
            self.push_full(PI * radius / speed, pose, node, sx, direction, anim, 0.0, true);
            self.segments.last_mut().unwrap().arc = radius * back;
        } else {
            self.face(direction);
        }
        let f = self.f;
        self.push_full((x - self.x).abs() / speed, key(Node::Stand), Node::Stand, x, f, anim, 0.0, true);
    }

    pub fn evaluate(&self, elapsed: f64, t: f64) -> Frame {
        let index = self.segments.iter().rposition(|s| s.start <= elapsed).unwrap_or(0);
        let seg = &self.segments[index];
        let into = elapsed - seg.start;
        let u = clamp01(into / seg.duration);
        let e = if seg.linear { u } else { smooth(u) };
        let base = mix(&seg.a, &seg.b, e);
        let x = seg.x0 + (seg.x1 - seg.x0) * e + seg.arc * (PI * u).sin();
        let steps = 2f64.max((seg.duration * 2.6 + 0.5).floor());
        let turning = seg.arc != 0.0 || seg.anim == Anim::Turn;
        let mut twist = 0.0;
        let facing;
        if turning {
            let progress = if seg.arc != 0.0 {
                u
            } else {
                smooth(u - (2.0 * PI * steps * u).sin() / (2.0 * PI * steps))
            };
            let a = (1.0 - seg.f0) * PI / 2.0;
            let delta = (seg.f0 - seg.f1) * PI / 2.0;
            let head = a + delta * clamp01(1.65 * progress);
            let hip = a + delta * clamp01(1.65 * progress - 0.65);
            facing = 1.0 - (head + hip) / PI;
            twist = head - hip;
        } else {
            facing = seg.f0 + (seg.f1 - seg.f0) * smooth(u);
        }
        let mut envelope = smooth(into.min(seg.duration - into) / 0.2);
        let last = self.segments.len() - 1;
        if (index == 0 && into < 0.2 && seg.anim != Anim::Still) || (index == last && seg.duration - into < 0.2 && 0.2 <= into) {
            envelope = 1.0;
        }
        let distance = if seg.anim == Anim::Turn {
            u * steps
        } else if seg.arc != 0.0 {
            u * PI * seg.arc.abs()
        } else {
            (x - seg.x0).abs()
        };
        let core = mix(&base, &special(&base, seg.anim, t, distance), envelope);
        Frame {
            pose: common(&core, t),
            core,
            node: seg.node,
            x,
            f: facing,
            anim: seg.anim,
            caption: seg.caption.clone(),
            lift: seg.lift * (PI * u).sin(),
            twist,
            bowl: None,
            ball: None,
            ball_anchor: None,
        }
    }
}

/// Stretch locomotion segments while keeping care actions and their markers in sync.
pub fn movement_timeline(script: &Script, speed: f64) -> std::borrow::Cow<'_, Script> {
    if speed == 1.0 {
        return std::borrow::Cow::Borrowed(script);
    }
    let mut timed = script.clone();
    timed.segments.clear();
    timed.t = 0.0;
    let mut starts: Vec<(f64, f64)> = Vec::new();
    for seg in &script.segments {
        starts.push((seg.start, timed.t));
        let duration = if matches!(seg.anim, Anim::Walk | Anim::Run) {
            seg.duration / speed
        } else {
            seg.duration
        };
        timed.segments.push(Segment {
            start: timed.t,
            duration,
            ..seg.clone()
        });
        timed.t += duration;
    }
    starts.push((script.t, timed.t));
    let lookup = |value: f64| {
        // A later segment with the same start (zero-length steps) overwrites earlier ones, like a dict.
        starts.iter().rev().find(|(old, _)| *old == value).map(|s| s.1).unwrap_or(value)
    };
    timed.marks = script.marks.iter().map(|(k, v)| (*k, lookup(*v))).collect();
    std::borrow::Cow::Owned(timed)
}

pub fn idle(width: f64, start: f64, salt: u64) -> Script {
    thread_local! {
        static CACHE: RefCell<Vec<((u64, u64, u64), Script)>> = const { RefCell::new(Vec::new()) };
    }
    let cache_key = (width.to_bits(), start.to_bits(), salt);
    if let Some(sc) = CACHE.with(|c| c.borrow().iter().find(|(k, _)| *k == cache_key).map(|(_, s)| s.clone())) {
        return sc;
    }
    let sc = build_idle(width, start, salt);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 32 {
            c.remove(0);
        }
        c.push((cache_key, sc.clone()));
    });
    sc
}

fn build_idle(width: f64, start: f64, salt: u64) -> Script {
    let mut sc = Script::new(width, None);
    let seed = seed_at(start, 0x5EED ^ salt);
    let choice = [0, 1, 2, 3, 4, 1, 5, 2, 1, 3, 5, 0][(seed % 12) as usize];
    let home = half(width);
    let (lo, hi) = sc.limits;
    match choice {
        5 => {
            sc.hold(1.0 + ((seed >> 6) % 3) as f64, Anim::Idle);
            sc.caption = "轉過來看你".into();
            sc.face(0.0);
            sc.hold(4.0 + ((seed >> 9) % 4) as f64, Anim::Idle);
            sc.caption = "坐著發呆".into();
            sc.face(1.0);
        }
        1 => {
            let d = (14 + ((seed >> 8) % 24)) as f64 * if (seed >> 4) & 1 == 1 { -1.0 } else { 1.0 };
            let x = if lo <= home + d && home + d <= hi { home + d } else { home - d };
            sc.caption = "在散步".into();
            sc.walk(clamp(x, lo, hi), false);
            sc.caption = "坐下來看看".into();
            sc.go(Node::Sit);
            sc.hold(2.5, Anim::Idle);
            sc.caption = "走回來".into();
            sc.walk(home, false);
            sc.face(1.0);
            sc.caption = "坐著發呆".into();
            sc.go(Node::Sit);
        }
        2 => {
            sc.hold(1.5, Anim::Idle);
            sc.caption = "在洗臉".into();
            sc.go(Node::Groom);
            sc.hold(5.0, Anim::Groom);
            sc.caption = "洗好臉了".into();
            sc.go(Node::Sit);
        }
        3 => {
            sc.hold(1.5, Anim::Idle);
            sc.caption = "打了個呵欠".into();
            sc.go(Node::Yawn);
            sc.hold(1.2, Anim::Still);
            sc.go(Node::Sit);
            sc.caption = "伸懶腰".into();
            sc.go(Node::Stretch);
            sc.hold(1.6, Anim::Still);
            sc.go(Node::Stand);
            sc.caption = "坐著發呆".into();
            sc.go(Node::Sit);
        }
        4 => {
            sc.caption = "趴下來休息".into();
            sc.go(Node::Loaf);
            sc.hold(9.0, Anim::Idle);
            sc.go(Node::Sit);
        }
        _ => {}
    }
    sc.caption = "坐著發呆".into();
    if sc.t < 20.0 {
        sc.hold(20.0 - sc.t, Anim::Idle);
    } else if sc.t > 20.0 {
        let k = 20.0 / sc.t;
        for seg in &mut sc.segments {
            seg.start *= k;
            seg.duration *= k;
        }
        sc.t = 20.0;
    }
    sc
}

pub const ACTIONS: [&str; 10] = ["eat", "pet", "play", "call", "look", "paw", "doze", "wake", "jump", "nap"];

pub fn action(act: &str, origin: Option<Origin>, width: f64) -> Option<Script> {
    let mut sc = Script::new(width, origin);
    let home = half(width);
    let (lo, hi) = sc.limits;
    let (x, node) = (sc.x, sc.node);
    let fs = if sc.f < 0.0 { -1.0 } else { 1.0 };
    sc.caption = "轉過來看你".into();
    sc.push(0.4, key(node), node, x, fs, Anim::Still);
    match act {
        "eat" => {
            let bx = (home + 20.0).min(hi + 11.0).min(width - 5.0);
            let direction = if bx >= x { 1.0 } else { -1.0 };
            let tx = clamp(bx - direction * 11.0, lo, hi);
            sc.bowl = Some(bx);
            sc.caption = "聞到飯香".into();
            sc.walk(tx, false);
            sc.face(direction);
            sc.caption = "正在吃飯".into();
            sc.go(Node::Eat);
            sc.marks.insert("eat0", sc.t);
            let (sx, sf) = (sc.x, sc.f);
            sc.push(6.5, EAT_LOW, Node::Eat, sx, sf, Anim::Eat);
            sc.marks.insert("eat1", sc.t);
            sc.caption = "吃飽了".into();
            sc.go(Node::Stand);
            sc.caption = "在舔嘴巴".into();
            sc.go(Node::Sit);
            sc.hold(2.4, Anim::Lick);
        }
        "pet" => {
            sc.caption = "被摸得呼嚕呼嚕".into();
            sc.go(Node::Sit);
            sc.face(0.0);
            sc.go(Node::Happy);
            sc.hold(3.5, Anim::Happy);
            sc.go(Node::Sit);
            sc.hold(0.6, Anim::Idle);
            sc.face(1.0);
        }
        "play" => {
            let direction = if x < width / 2.0 { 1.0 } else { -1.0 };
            let bx = clamp(if direction > 0.0 { hi + 6.0 } else { lo - 6.0 }, 4.0, width - 4.0);
            sc.ball = Some((x + direction * 4.0, bx));
            sc.caption = "看到球了！".into();
            sc.go(Node::Stand);
            sc.face(direction);
            sc.go(Node::Crouch);
            sc.hold(0.7, Anim::Wiggle);
            sc.caption = "在追球".into();
            sc.go(Node::Stand);
            sc.walk(bx - direction * 13.0, true);
            sc.go(Node::Crouch);
            sc.hold(0.35, Anim::Wiggle);
            sc.caption = "撲！".into();
            sc.go(Node::Air);
            let (px, ff) = (sc.x + direction * 6.0, sc.f);
            sc.push_full(0.45, key(Node::Air), Node::Air, px, ff, Anim::Still, 3.0, true);
            sc.go(Node::Crouch);
            sc.go(Node::Stand);
            sc.catch_x = sc.x;
            sc.caption = "抓到球了".into();
            sc.go(Node::Sit);
            sc.go(Node::Happy);
            sc.hold(1.8, Anim::Happy);
            sc.go(Node::Sit);
        }
        "look" => {
            sc.caption = "抬頭聽你說".into();
            sc.go(Node::Sit);
            sc.face(0.0);
            let mut tilt = key(Node::Sit);
            tilt.tilt += 0.35;
            tilt.head += super::cplx::c(0.3, 0.4);
            let (x0, f0) = (sc.x, sc.f);
            sc.push(0.35, tilt, Node::Sit, x0, f0, Anim::Still);
            sc.push(1.4, tilt, Node::Sit, x0, f0, Anim::Still);
            sc.push(0.4, key(Node::Sit), Node::Sit, x0, f0, Anim::Still);
            sc.hold(1.2, Anim::Idle);
            sc.face(1.0);
        }
        "paw" => {
            sc.caption = "邊看邊洗臉".into();
            sc.go(Node::Sit);
            sc.go(Node::Groom);
            sc.hold(1.6, Anim::Groom);
            sc.go(Node::Sit);
            sc.hold(0.4, Anim::Idle);
        }
        "call" => {
            sc.caption = "回了你一聲".into();
            sc.go(Node::Sit);
            sc.face(0.0);
            sc.go(Node::Meow);
            sc.hold(1.6, Anim::Meow);
            sc.go(Node::Sit);
            sc.hold(1.0, Anim::Idle);
        }
        "jump" => {
            let mut direction = fs;
            if x + direction * 10.0 > hi || x + direction * 10.0 < lo {
                direction = -direction;
            }
            sc.caption = "準備跳".into();
            sc.go(Node::Stand);
            sc.face(direction);
            sc.go(Node::Crouch);
            sc.hold(0.5, Anim::Wiggle);
            sc.caption = "跳了起來".into();
            sc.go(Node::Air);
            let (jx, ff) = (clamp(sc.x + direction * 10.0, lo.min(sc.x), hi.max(sc.x)), sc.f);
            sc.push_full(0.7, key(Node::Air), Node::Air, jx, ff, Anim::Still, 3.1, true);
            sc.go(Node::Crouch);
            sc.go(Node::Stand);
            sc.caption = "落地".into();
            sc.go(Node::Sit);
            sc.hold(0.8, Anim::Idle);
        }
        "nap" => {
            sc.caption = "被你哄睡了".into();
            sc.go(Node::Sleep);
            sc.hold(20.0, Anim::Sleep);
            sc.caption = "醒來了".into();
            sc.go(Node::Loaf);
            sc.caption = "伸懶腰".into();
            sc.go(Node::Stretch);
            sc.hold(1.4, Anim::Still);
            sc.go(Node::Stand);
            sc.go(Node::Sit);
        }
        "doze" => {
            sc.caption = "等到睡著了".into();
            sc.go(Node::Sleep);
            sc.hold(4.0 * 3600.0, Anim::Sleep);
        }
        "wake" => {
            sc.caption = "醒來了".into();
            sc.go(Node::Loaf);
            sc.caption = "伸懶腰".into();
            sc.go(Node::Stretch);
            sc.hold(1.4, Anim::Still);
            sc.go(Node::Stand);
            sc.go(Node::Sit);
            sc.caption = "跟你說好了".into();
            sc.face(0.0);
            sc.go(Node::Meow);
            sc.hold(1.6, Anim::Meow);
            sc.go(Node::Sit);
        }
        _ => return None,
    }
    sc.caption = "走回原位".into();
    sc.walk(home, false);
    sc.face(1.0);
    sc.caption = "坐著發呆".into();
    sc.go(Node::Sit);
    sc.hold(0.5, Anim::Idle);
    Some(sc)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playback {
    pub start: f64,
    pub width: f64,
    pub script: Script,
}

fn parse_origin(fr: &Value) -> Option<Origin> {
    let x = py_float(fr.get("x")?)?;
    let f = py_float(fr.get("f")?)?;
    let n = match fr.get("n")? {
        Value::Number(n) => n.as_i64()?,
        Value::Bool(b) => *b as i64,
        _ => return None,
    };
    if !(0..NODES.len() as i64).contains(&n) || !x.is_finite() || !f.is_finite() {
        return None;
    }
    let values: Vec<f64> = fr
        .get("p")?
        .as_array()?
        .iter()
        .map(|v| match v {
            Value::Number(n) => n.as_f64(),
            Value::Bool(b) => Some(*b as i64 as f64),
            _ => None,
        })
        .collect::<Option<_>>()?;
    Some((Pose::from_slice(&values)?, NODES[n as usize], x, f))
}

pub fn playback(data: &Value, width: f64) -> Option<Playback> {
    let start = py_float(data.get("t")?)?;
    let mut aw = match data.get("w") {
        None => 0.0,
        Some(v) => py_float(v)?,
    };
    if !start.is_finite() || !aw.is_finite() {
        return None;
    }
    if aw <= 0.0 {
        aw = width;
    }
    let origin = data.get("from").and_then(parse_origin);
    let act = data.get("act")?.as_str()?;
    let script = action(act, origin, aw)?;
    Some(Playback { start, width: aw, script })
}

pub fn read_pane(path: &Path, width: f64) -> Option<Playback> {
    thread_local! {
        static CACHE: RefCell<Vec<(Vec<u8>, u64, Option<Playback>)>> = const { RefCell::new(Vec::new()) };
    }
    let content = std::fs::read(path).ok()?;
    let cached = CACHE.with(|c| {
        c.borrow()
            .iter()
            .find(|(b, w, _)| *b == content && *w == width.to_bits())
            .map(|(_, _, p)| p.clone())
    });
    if let Some(p) = cached {
        return p;
    }
    let pane = std::str::from_utf8(&content)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| playback(&v, width));
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 8 {
            c.remove(0);
        }
        c.push((content, width.to_bits(), pane.clone()));
    });
    pane
}

pub fn state(pane: Option<&Playback>, t: f64, width: f64, idle_salt: u64, movement_speed: f64) -> Frame {
    let mut anchor = 0.0;
    if let Some(pane) = pane
        && t >= pane.start
    {
        let sc = movement_timeline(&pane.script, movement_speed);
        let elapsed = t - pane.start;
        if elapsed < sc.t {
            let mut st = sc.evaluate(elapsed, t);
            let (lo, hi) = bounds(width);
            let (old_lo, old_hi) = bounds(pane.width);
            let fit = |x: f64| {
                if pane.width == width {
                    x
                } else if pane.width < width || old_hi <= old_lo {
                    x - half(pane.width) + half(width)
                } else {
                    lo + (x - old_lo) * (hi - lo) / (old_hi - old_lo)
                }
            };
            st.x = clamp(fit(st.x), lo, hi);
            if let Some(bowl) = sc.bowl {
                let (a, b) = (sc.marks["eat0"], sc.marks["eat1"]);
                st.bowl = Some((clamp(fit(bowl), 4.0, width - 4.0), clamp01(1.0 - (elapsed - a) / (b - a))));
            }
            if let Some((start, end)) = sc.ball {
                let u = (elapsed / 1.6).min(1.0);
                let travel = 1.0 - (1.0 - u).powi(2);
                let x = start + (end - start) * travel;
                // Desktop sprites keep their own pixel scale on different-sized screens.
                // Move the ball between paw-relative anchors at release and catch.
                let origin_x = sc.segments[0].x0;
                let anchor = origin_x + (sc.catch_x - origin_x) * travel;
                st.ball_anchor = Some((fit(anchor), x - anchor));
                st.ball = Some((clamp(fit(x), 4.0, width - 4.0), 8.0 * (1.0 - u).powf(1.5) * (u * 2.5 * PI).cos().abs()));
            }
            return st;
        }
        anchor = pane.start + sc.t;
    }
    let period = 20.0 / movement_speed;
    let start = anchor + ((t - anchor) / period).floor().max(0.0) * period;
    let sc = idle(width, start, idle_salt);
    movement_timeline(&sc, movement_speed).evaluate(t - start, t)
}

pub fn message(what: &str, name: &str) -> Option<String> {
    let template = match what {
        "eat" => "你放了一碗飯，{} 走過去吃。",
        "pet" => "你摸了摸 {}。",
        "play" => "你丟了一顆球給 {}。",
        "call" => "你叫了 {} 一聲。",
        "look" => "{} 抬頭看你。",
        "paw" => "{} 邊看邊洗臉。",
        "doze" => "{} 睡著了。",
        "wake" => "{} 醒來了。",
        "jump" => "{} 跳！",
        "nap" => "你哄 {} 睡覺。",
        _ => return None,
    };
    Some(template.replace("{}", name))
}

pub fn act(what: &str, cols: f64, scale: f64, name: &str, path: &Path, idle_salt: u64, movement_speed: f64) -> std::io::Result<String> {
    let Some(msg) = message(what, name) else {
        return Ok("可以用：eat（吃飯）、pet（摸摸）、play（丟球）、call（叫牠）、jump（跳）、nap（哄睡）".into());
    };
    start_action(what, cols, scale, path, idle_salt, movement_speed)?;
    Ok(msg)
}

/// Publish an action and return the playback timestamp used by renderers.
pub fn start_action(what: &str, cols: f64, scale: f64, path: &Path, idle_salt: u64, movement_speed: f64) -> std::io::Result<f64> {
    let cols = clamp(cols, 40.0, 400.0);
    let width = world_width(cols, fit_scale(cols, scale));
    let t = now();
    let frame = state(read_pane(path, width).as_ref(), t, width, idle_salt, movement_speed);
    let data = json!({"act": what, "t": t, "w": width as i64, "from": frame.origin()});
    write_atomic(path, data.to_string().as_bytes())?;
    Ok(t)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, bytes)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
