//! Exercise interrupted animations at 5 ms intervals across every action.

use super::animation::{Playback, action, state};
use super::cplx::{C, c};
use super::poses::{POSE_LEN, clamp};

fn interrupt(what: &str, pane: Option<&Playback>, t: f64, width: f64) -> Option<Playback> {
    let fr = state(pane, t, width, 0, 1.0);
    let script = action(what, Some((fr.core, fr.node, fr.x, fr.f)), width)?;
    Some(Playback { start: t, width, script })
}

pub fn trace(cols: f64) {
    let width = clamp(cols, 40.0, 160.0);
    let acts = ["eat", "pet", "play", "call", "jump", "nap", "look", "paw", "wake", "doze"];
    let mut worst = 0.0f64;
    for (index, what) in acts.iter().enumerate() {
        for k in 0..12usize {
            let kf = k as f64;
            let trigger = 1763370000.0 + 20.0 * (index * 12 + k) as f64 + 1.7 * kf;
            let prev = if k % 3 == 2 {
                interrupt(acts[(index + 1) % acts.len()], None, trigger - 2.3 - kf * 0.4, width)
            } else {
                None
            };
            let pane = interrupt(what, prev.as_ref(), trigger, width);
            let mut last: Option<super::animation::Frame> = None;
            let mut t = trigger - 1.0;
            while t < trigger + 70.0 {
                let cur = state(if t < trigger { prev.as_ref() } else { pane.as_ref() }, t, width, 0, 1.0);
                if let Some(last) = &last {
                    let (a, b) = (last.pose.array(), cur.pose.array());
                    let d = (0..POSE_LEN - 2).map(|i| (a[i] - b[i]).abs()).fold(0.0, f64::max);
                    let (dx, df) = ((last.x - cur.x).abs(), (last.f - cur.f).abs());
                    let score = d.max(dx / 1.2).max(df * 2.0);
                    worst = worst.max(score);
                    let p = &cur.pose;
                    let ear = p.head + c(1.0, 5.3) * (p.head_r / 3.2) * C::cis(p.tilt);
                    let top = cur.lift + 0.9 * (ear.im + 0.6) + 1.0;
                    if top > 21.0 {
                        println!("切耳 {what} k={k} t={:+.2} 高 {top:.1} {}", t - trigger, cur.node.name());
                    }
                    if score > 0.5 {
                        println!(
                            "{what} k={k} t={:+.2} 跳 {score:.2}（姿勢 {d:.2} x {dx:.2} 面向 {df:.2}）{}→{} {}→{}",
                            t - trigger,
                            last.node.name(),
                            cur.node.name(),
                            last.caption,
                            cur.caption
                        );
                    }
                }
                last = Some(cur);
                t += 0.005;
            }
        }
    }
    println!("最大單幀變化 {worst:.2}");
}
