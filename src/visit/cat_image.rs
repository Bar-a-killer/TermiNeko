//! Reuse the terminal animation renderer for transparent desktop sprites.

use std::sync::{Mutex, OnceLock};

use image::{Rgba, RgbaImage};

use crate::fmt::round_int;
use crate::term::animation::Frame;
use crate::term::appearance::Coat;
use crate::term::draw::Layer;
use crate::term::scene::{NONE, Palette, base_colors, bowl_layer, coat_colors, draw_ball, pixels};

/// Give each desktop cat its own resting position without changing its animation.
pub fn desktop_frame_x(frame_x: f64, idle_salt: u64, world_width: f64) -> f64 {
    // Interpolate toward the resting position so the entire route fits on screen.
    // Clipping individual frames would leave the cat running in place at the edges.
    let resting_x = (world_width / 2.0).floor() + (idle_salt % 81) as f64 - 40.0;
    0.875 * frame_x + 0.125 * resting_x
}

pub fn cat_sprite(frame: &Frame, width: usize, height: usize, scale: f64, coat: Option<&Coat>) -> RgbaImage {
    let mut local = frame.clone();
    local.x = width as f64 / scale / 2.0;
    let chars = pixels(&local, width, height, scale, coat).0;
    rgba(&chars, &coat_colors(coat, None))
}

pub fn rgba(chars: &Layer, palette: &Palette) -> RgbaImage {
    let mut image = RgbaImage::new(chars.w as u32, chars.h as u32);
    for (i, &ch) in chars.data.iter().enumerate() {
        let color = palette[ch as usize];
        let pixel = if color == NONE {
            Rgba([((color >> 16) & 255) as u8, ((color >> 8) & 255) as u8, (color & 255) as u8, 0])
        } else {
            Rgba([((color >> 16) & 255) as u8, ((color >> 8) & 255) as u8, (color & 255) as u8, 255])
        };
        image.put_pixel((i % chars.w) as u32, (i / chars.w) as u32, pixel);
    }
    image
}

fn cached<K: PartialEq + Copy>(cache: &Mutex<Vec<(K, RgbaImage)>>, key: K, limit: usize, make: impl FnOnce() -> RgbaImage) -> RgbaImage {
    let mut c = cache.lock().unwrap();
    if let Some((_, img)) = c.iter().find(|(k, _)| *k == key) {
        return img.clone();
    }
    let img = make();
    if c.len() >= limit {
        c.remove(0);
    }
    c.push((key, img.clone()));
    img
}

/// Eating position in normalized coordinates, plus the offset to the cat's mouth in sprite pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoodBowl {
    pub x: f64,
    pub offset: f64,
    pub level: f64,
}

impl FoodBowl {
    pub const LIFT: f64 = 0.0;

    pub fn left(&self, area_width: f64, sprite_width: f64, scale: f64) -> i64 {
        let center = self.x * (area_width - sprite_width) + sprite_width / 2.0;
        round_int(center + (self.offset - 8.0) * scale) as i64
    }

    pub fn image(&self, scale: u32) -> RgbaImage {
        let level = if self.level > 0.66 {
            1.0
        } else if self.level > 0.33 {
            0.5
        } else if self.level > 0.02 {
            0.1
        } else {
            0.0
        };
        static CACHE: OnceLock<Mutex<Vec<((u64, u32), RgbaImage)>>> = OnceLock::new();
        cached(CACHE.get_or_init(Default::default), (f64::to_bits(level), scale), 8, || {
            let canvas = Layer::new(16 * scale as usize, 10 * scale as usize);
            rgba(&bowl_layer(&canvas, 2.0 * scale as f64, 0.0, level), &base_colors())
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayBall {
    pub x: f64,
    /// Pixels above the ground at the default desktop zoom.
    pub lift: f64,
    /// Horizontal distance from the animation anchor in sprite pixels.
    pub offset: f64,
}

impl PlayBall {
    pub fn left(&self, area_width: f64, sprite_width: f64, scale: f64) -> i64 {
        let center = self.x * (area_width - sprite_width) + sprite_width / 2.0;
        round_int(center + (self.offset - 4.0) * scale) as i64
    }

    pub fn image(&self, scale: u32) -> RgbaImage {
        static CACHE: OnceLock<Mutex<Vec<(u32, RgbaImage)>>> = OnceLock::new();
        cached(CACHE.get_or_init(Default::default), scale, 2, || {
            let mut canvas = Layer::new(8 * scale as usize, 8 * scale as usize);
            draw_ball(&mut canvas, 2.0 * scale as f64, 2.0, 0.0);
            rgba(&canvas, &base_colors())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::animation::{Playback, Script, act, action, movement_timeline, read_pane, state};
    use crate::term::geometry::{MUZZLE, primitives};
    use crate::term::poses::{Anim, Node, key};

    #[test]
    fn existing_cat_animation_can_be_drawn_as_transparent_desktop_sprite() {
        let frame = state(None, 1000.0, 48.0, 0, 1.0);
        let image = cat_sprite(&frame, 96, 64, 2.0, None);
        assert_eq!(image.dimensions(), (96, 64));
        assert!(image.pixels().any(|p| p[3] != 0));
        assert_eq!(image.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn separate_desktop_cats_do_not_share_idle_motion_or_position() {
        let start = 1_800_000_000.0;
        let differ = (0..120).any(|e| {
            let a = state(None, start + e as f64, 160.0, 1, 1.0);
            let b = state(None, start + e as f64, 160.0, 2, 1.0);
            (a.node, a.anim, a.x) != (b.node, b.anim, b.x)
        });
        assert!(differ);
        assert_ne!(desktop_frame_x(80.0, 1, 160.0), desktop_frame_x(80.0, 2, 160.0));
    }

    #[test]
    fn desktop_action_starts_from_its_own_idle_position() {
        let timestamp = 1_800_000_283.0;
        let before = state(None, timestamp, 160.0, 1, 1.0).x;
        assert_ne!(before, state(None, timestamp, 160.0, 0, 1.0).x);
        let dir = tempfile::tempdir().unwrap();
        let pane = dir.path().join("pane.json");
        // `act` reads NEKO_NOW; set it only inside this test's process-wide window.
        unsafe { std::env::set_var("NEKO_NOW", "1800000283") };
        act("pet", 160.0, 1.0, "測試", &pane, 1, 1.0).unwrap();
        unsafe { std::env::remove_var("NEKO_NOW") };
        assert_eq!(state(read_pane(&pane, 160.0).as_ref(), timestamp, 160.0, 1, 1.0).x, before);
    }

    #[test]
    fn desktop_horizontal_stride_is_shorter_in_both_directions() {
        let home = desktop_frame_x(80.0, 45, 160.0);
        assert!(home > 80.0);
        for delta in [-8.0, 8.0] {
            assert_eq!(desktop_frame_x(80.0 + delta, 45, 160.0) - home, delta * 0.875);
        }
    }

    #[test]
    fn desktop_walk_and_run_take_longer_to_cover_the_same_route() {
        let mut script = Script::new(160.0, None);
        script.walk(100.0, false);
        script.walk(60.0, true);
        let timed = movement_timeline(&script, 0.875);
        for (before, after) in script.segments.iter().zip(&timed.segments) {
            if !matches!(before.anim, Anim::Walk | Anim::Run) {
                assert_eq!(before.duration, after.duration);
                continue;
            }
            assert_eq!((before.x0, before.x1), (after.x0, after.x1));
            assert!((before.duration / after.duration - 0.875).abs() < 1e-9);
        }
    }

    #[test]
    fn blue_desktop_bowl_empties_without_moving() {
        let full = FoodBowl {
            x: 0.6,
            offset: 22.0,
            level: 1.0,
        };
        let empty = FoodBowl {
            x: 0.6,
            offset: 22.0,
            level: 0.0,
        };
        assert_eq!(full.left(1920.0, 0.0, 1.0), empty.left(1920.0, 0.0, 1.0));
        for bowl in [full, empty] {
            assert_eq!(bowl.image(1).get_pixel(8, 5).0, [91, 141, 217, 255]);
        }
        assert_eq!(full.image(1).get_pixel(8, 0).0, [154, 98, 50, 255]);
        assert_eq!(empty.image(1).get_pixel(8, 0)[3], 0);
    }

    #[test]
    fn first_bites_reach_food_above_the_rim_then_lower_as_the_bowl_empties() {
        let meal = action("eat", None, 160.0).unwrap();
        let (start, end) = (meal.marks["eat0"], meal.marks["eat1"]);
        let heights: Vec<f64> = (0..((end - start) * 30.0) as usize)
            .map(|i| {
                let elapsed = start + i as f64 / 30.0;
                primitives(&meal.evaluate(elapsed, elapsed).pose)
                    .iter()
                    .filter(|p| p.part == MUZZLE)
                    .map(|p| (p.ay - p.r1).min(p.by - p.r2))
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        let first = heights[..60].iter().copied().fold(f64::INFINITY, f64::min);
        let last = heights[heights.len() - 30..].iter().copied().fold(f64::INFINITY, f64::min);
        assert!(first >= 4.0); // Top of the blue rim in scene::bowl_layer.
        assert!(last < first);
    }

    #[test]
    fn chasing_cat_moves_until_it_reaches_the_ball_on_either_desktop_edge() {
        let mut distances = Vec::new();
        for (origin, salt, direction) in [(81.0, 0u64, -1.0), (79.0, 80, 1.0), (110.0, 40, -1.0)] {
            let script = action("play", Some((key(Node::Stand), Node::Stand, origin, direction)), 160.0).unwrap();
            let chase = movement_timeline(&script, 0.875);
            let run = chase.segments.iter().find(|s| s.anim == Anim::Run).unwrap();
            let distance = (desktop_frame_x(run.x1, salt, 160.0) - desktop_frame_x(run.x0, salt, 160.0)).abs();
            distances.push((distance, run.duration));
            let ball = desktop_frame_x(chase.ball.unwrap().1, salt, 160.0);
            let mut previous = desktop_frame_x(run.x0, salt, 160.0);
            for step in 1..31 {
                let t = run.start + run.duration * step as f64 / 31.0;
                let position = desktop_frame_x(chase.evaluate(t, t).x, salt, 160.0);
                assert!(direction * (position - previous) > 0.0);
                assert!(direction * (ball - position) > 0.0);
                previous = position;
            }
        }
        let (short_distance, short_duration) = distances[0];
        let (long_distance, long_duration) = distances[2];
        assert!(long_distance > short_distance);
        assert!((long_duration / short_duration - long_distance / short_distance).abs() < 1e-9);
    }

    #[test]
    fn landed_ball_stays_within_paw_reach_at_different_screen_sizes_and_zoom() {
        for (origin, direction) in [(81.0, -1.0), (79.0, 1.0)] {
            let chase = action("play", Some((key(Node::Stand), Node::Stand, origin, direction)), 160.0).unwrap();
            let caught = chase.segments.iter().find(|s| s.caption == "抓到球了").unwrap().start;
            let frame = state(
                Some(&Playback {
                    start: 0.0,
                    width: 160.0,
                    script: chase,
                }),
                caught,
                160.0,
                0,
                1.0,
            );
            let (x, offset) = frame.ball_anchor.unwrap();
            let prop = PlayBall {
                x: desktop_frame_x(x, 0, 160.0) / 160.0,
                lift: frame.ball.unwrap().1 * 2.0,
                offset: offset * 2.0,
            };
            for (width, scale) in [(800.0, 0.5), (1920.0, 1.0), (3840.0, 5.0)] {
                let cat_center = desktop_frame_x(frame.x, 0, 160.0) / 160.0 * width;
                let ball_center = prop.left(width, 0.0, scale) as f64 + 4.0 * scale;
                let reach = direction * (ball_center - cat_center) / scale;
                assert!((12.0..=16.0).contains(&reach), "{reach}");
            }
        }
    }

    fn standing() -> Frame {
        use crate::term::poses::{Anim, Node, STAND};
        Frame::new(STAND, Node::Stand, 0.0, 1.0, Anim::Still)
    }

    #[test]
    fn white_markings_follow_separate_body_parts_and_keep_silhouette() {
        use crate::term::appearance::{Coat, Pattern};
        let frame = standing();
        let coat = Coat {
            main: 0x101010,
            stripe: 0xCA9245,
            pattern: Pattern::Solid,
            chest: 0,
            front: 0,
            ..Coat::default()
        };
        let plain = cat_sprite(&frame, 96, 64, 2.0, Some(&coat));
        let mut masks: Vec<Vec<bool>> = Vec::new();
        for field in 0..4 {
            let mut marked = coat;
            *[&mut marked.front, &mut marked.rear, &mut marked.chest, &mut marked.tip][field] = 60;
            let marked = cat_sprite(&frame, 96, 64, 2.0, Some(&marked));
            assert!(marked.pixels().zip(plain.pixels()).all(|(a, b)| a[3] == b[3]));
            let changed: Vec<bool> = marked.pixels().zip(plain.pixels()).map(|(a, b)| a != b).collect();
            assert!(changed.iter().any(|&c| c));
            assert!(masks.iter().all(|m| !m.iter().zip(&changed).any(|(a, b)| *a && *b)));
            masks.push(changed);
        }
        let striped = cat_sprite(
            &frame,
            96,
            64,
            2.0,
            Some(&Coat {
                pattern: Pattern::Tabby,
                ..coat
            }),
        );
        assert_ne!(striped, plain);
    }

    #[test]
    fn patterns_change_markings_with_the_same_colors() {
        use crate::term::appearance::{Coat, Pattern};
        let frame = standing();
        let shapes: std::collections::HashSet<Vec<u8>> = Pattern::ALL
            .iter()
            .map(|(pattern, _)| {
                let coat = Coat {
                    main: 0xEEEEEE,
                    stripe: 0x141414,
                    pattern: *pattern,
                    chest: 0,
                    front: 0,
                    ..Coat::default()
                };
                cat_sprite(&frame, 96, 64, 2.0, Some(&coat)).into_raw()
            })
            .collect();
        assert_eq!(shapes.len(), Pattern::ALL.len());
    }
}
