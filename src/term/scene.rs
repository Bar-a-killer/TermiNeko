//! Compose props and captions and encode the Claude Code Raster cells.

use std::path::Path;

use base64::Engine;

use super::animation::{Frame, fit_scale, now, read_pane, state, world_width};
use super::appearance::{Coat, load_coat};
use super::care::StatusLine;
use super::colors::fur_color;
use super::draw::{Layer, draw};
use super::geometry::primitives;
use super::poses::{Anim, Node, Pose, clamp};
use crate::fmt;

pub const NONE: u32 = 0x0100_0000;

pub const PALETTE: [(u8, u32); 30] = [
    (b'k', 0x3A2618),
    (b'o', 0xF2A250),
    (b's', 0xD8873A),
    (b't', 0xB36A2A),
    (b'g', 0xE8974A),
    (b'V', 0xB9A690),
    (b'P', 0xD98494),
    (b'l', 0xFFC47E),
    (b'd', 0xCC7A2C),
    (b'D', 0xC27026),
    (b'K', 0x8F5220),
    (b'w', 0xFFF6EA),
    (b'W', 0xE0D2BF),
    (b'p', 0xF4A0B0),
    (b'n', 0xE7798C),
    (b'e', 0x2B1D14),
    (b'a', 0xA9C552),
    (b'm', 0x9A5440),
    (b'M', 0x5A2324),
    (b'b', 0x5B8DD9),
    (b'B', 0x3F6FB8),
    (b'c', 0xAACCF4),
    (b'u', 0x294C79),
    (b'f', 0x9A6232),
    (b'h', 0xD49955),
    (b'F', 0x8F5220), // Food shadow, independent of the cat outline.
    (b'r', 0xE0483C),
    (b'R', 0xFF9A8A),
    (b'v', 0xBD3936),
    (b'q', 0x913032),
];

pub type Palette = [u32; 256];

pub fn base_colors() -> Palette {
    let mut colors = [NONE; 256];
    for (ch, rgb) in PALETTE {
        colors[ch as usize] = rgb;
    }
    colors
}

pub fn coat_colors(coat: Option<&Coat>, main: Option<u32>) -> Palette {
    let mut colors = base_colors();
    if coat.is_none() && main.is_none() {
        return colors;
    }
    let main = main.unwrap_or_else(|| coat.unwrap().main);
    // A custom coat keeps its stripe color. The original tabby takes darker shades of the chosen fur.
    let stripe: (u32, &[f64]) = match coat {
        Some(c) => (c.stripe, &[1.17, 1.0, 0.74]),
        None => (main, &[0.93, 0.76, 0.68]),
    };
    let groups: [(&[u8], u32, &[f64]); 3] = [
        (b"lost", main, &[1.17, 1.0, 0.82, 0.64]),
        (b"gdD", stripe.0, stripe.1),
        (b"kK", main, &[0.24, 0.46]),
    ];
    for (chars, base, factors) in groups {
        for (&ch, &factor) in chars.iter().zip(factors) {
            let channel = |shift: u32| {
                let c = ((base >> shift) & 255) as f64;
                (fmt::round_int(c * factor + if factor > 1.0 { 8.0 } else { 0.0 })).min(255.0) as u32
            };
            colors[ch as usize] = channel(16) << 16 | channel(8) << 8 | channel(0);
        }
    }
    colors
}

#[allow(clippy::too_many_arguments)]
pub fn render(pose: &Pose, w: usize, h: usize, scale: f64, x: f64, facing: f64, lift: f64, twist: f64, coat: Option<&Coat>) -> (Layer, f64, f64) {
    let markings = coat.map(Coat::markings);
    draw(&primitives(pose), &pose.array(), w, h, scale, x, facing, lift, twist, &markings)
}

pub fn pixels(frame: &Frame, w: usize, h: usize, k: f64, coat: Option<&Coat>) -> (Layer, f64, f64) {
    render(&frame.pose, w, h, k, frame.x, frame.f, frame.lift, frame.twist, coat)
}

pub fn art(layer: &mut Layer, k: f64, x: f64, top: f64, rows: &[&str]) {
    let (h, w) = (layer.h as i64, layer.w as i64);
    for (j, row) in rows.iter().enumerate() {
        let bottom = top - j as f64;
        let y0 = h - ((bottom + 1.0) * k).floor() as i64;
        let y1 = h - (bottom * k).floor() as i64;
        for (i, ch) in row.bytes().enumerate() {
            if ch == b'.' {
                continue;
            }
            let x0 = ((x + i as f64) * k).floor() as i64;
            let x1 = ((x + i as f64 + 1.0) * k).floor() as i64;
            for r in y0.max(0)..h.min(y1).max(0) {
                for c in x0.max(0)..w.min(x1).max(0) {
                    layer.set(r as usize, c as usize, ch);
                }
            }
        }
    }
}

pub fn draw_ball(layer: &mut Layer, k: f64, x: f64, height: f64) {
    let (h, w) = (layer.h as i64, layer.w as i64);
    let diameter = 2i64.max((4.0 * k + 0.5).floor() as i64);
    let radius = diameter as f64 / 2.0;
    let left = (x * k - radius + 0.5).floor() as i64;
    let top = h - (height * k + 0.5).floor() as i64 - diameter;
    let (x0, x1) = (left.max(0), w.min(left + diameter));
    let (y0, y1) = (top.max(0), h.min(top + diameter));
    // Sample the visible hemisphere at screen-pixel centers, lit from the upper left.
    for row in y0..y1 {
        for col in x0..x1 {
            let dx = (col as f64 + 0.5 - left as f64 - radius) / radius;
            let dy = (row as f64 + 0.5 - top as f64 - radius) / radius;
            let depth_sq = 1.0 - dx * dx - dy * dy;
            if depth_sq < 0.0 {
                continue;
            }
            let light = 0.65 * depth_sq.max(0.0).sqrt() - 0.45 * dx - 0.6 * dy;
            let color = if light > 0.89 {
                b'R'
            } else if light >= 0.4 {
                b'r'
            } else if light >= 0.05 {
                b'v'
            } else {
                b'q'
            };
            layer.set(row as usize, col as usize, color);
        }
    }
}

const BOWL_BACK: [&str; 6] = [
    ".......BBBbbbbbbbbbbbbBBB.......",
    "....BBcccBBBBBBBBBBBBBBbbBBB....",
    "..BccBBuuuuuuuuuuuuuuuuuuBBBBB..",
    ".BcBBuuuuuuuuuuuuuuuuuuuuuuuBBB.",
    "BcBBuuuuuuuuuuuuuuuuuuuuuuuuuBBB",
    "BBuuuuuuuuuuuuuuuuuuuuuuuuuuuuBB",
];
const FOOD: [&str; 9] = [
    ".......hhf..hfff........",
    "....hhfffffffFffF.hh....",
    "...hffffFffhhfFfffhff...",
    "..fffFhfffFffffhhfffff..",
    "..hhfffFFhfffhhfffFFhf..",
    ".hfffFfffffFffffFffhfff.",
    "fffFhffhhfFffhhfffFffffF",
    "FhhfffFFhhfffFhffFFhhfff",
    "FfffFFfFfffFFFfffFffffFF",
];
const BOWL_FRONT: [&str; 14] = [
    ".c............................B.",
    "ccB..........................bBB",
    "BcccBB....................BbbBBu",
    "BbbcccccccbbbbbbbbbbbbbbbbbBBBBu",
    "BbbbbbccccccccbbbbbbbbbbbbbBBBuu",
    ".BbcbbbbbbbbbbbbbbbbbbbbbbBBBuu.",
    ".BbcbbbbbbbbbbbbbbbbbbbbbbBBBuu.",
    "..BbcbbbbbbbbbbbbbbbbbbbbBBBuu..",
    "..BbcbbbbbbbbbbbbbbbbbbbBBBBuu..",
    "...BbbbbbbbbbbbbbbbbbbbBBBBuu...",
    "....BbbbbbbbbbbbbbbbbBBBBBuu....",
    ".....BBbbbbbbbbbbBBBBBBBuuu.....",
    "......uuuBBBBBBBBBBBBBuuuu......",
    "........uuuuuuuuuuuuuuuu........",
];

pub fn bowl_layer(cat: &Layer, k: f64, x: f64, level: f64) -> Layer {
    let mut layer = Layer::new(cat.w, cat.h);
    // Four sprite pixels per world unit, on the same ground line as the cat.
    let (scale, left) = (k / 4.0, x * 4.0);
    art(&mut layer, scale, left, 15.0, &BOWL_BACK);
    if level > 0.02 {
        let food_top = if level > 0.66 {
            19.0
        } else if level > 0.33 {
            15.0
        } else {
            12.0
        };
        art(&mut layer, scale, left + 4.0, food_top, &FOOD);
    }
    for (out, &c) in layer.data.iter_mut().zip(&cat.data) {
        if c != b' ' {
            *out = c;
        }
    }
    art(&mut layer, scale, left, 13.0, &BOWL_FRONT);
    layer
}

/// One half-block terminal cell: character, foreground, background (`NONE` for default).
pub type Cell = (u32, u32, u32);

pub struct Cells {
    pub w: usize,
    pub h: usize,
    pub data: Vec<Cell>,
}

impl Cells {
    pub fn get(&self, row: usize, col: usize) -> Cell {
        self.data[row * self.w + col]
    }

    pub fn row(&self, row: usize) -> &[Cell] {
        &self.data[row * self.w..(row + 1) * self.w]
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.data.len() * 12);
        for (a, b, c) in &self.data {
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
            out.extend_from_slice(&c.to_le_bytes());
        }
        out
    }
}

pub fn scene(frame: &Frame, w: usize, h: usize, k: f64, t: f64) -> Cells {
    let coat = load_coat();
    let main = fur_color().unwrap_or(None);
    let palette = coat_colors(coat.as_ref(), main);
    let (cat, hx, hy) = pixels(frame, w, h, k, coat.as_ref());
    let mut layer = match frame.bowl {
        Some((bx, level)) => bowl_layer(&cat, k, (bx + 0.5).floor() - 4.0, level),
        None => cat,
    };
    if let Some((x, height)) = frame.ball {
        draw_ball(&mut layer, k, x, height);
    }
    let rows = h / 2;
    let mut cells = Cells {
        w,
        h: rows,
        data: Vec::with_capacity(rows * w),
    };
    for r in 0..rows {
        for c in 0..w {
            let top = palette[layer.get(2 * r, c) as usize];
            let bottom = palette[layer.get(2 * r + 1, c) as usize];
            let ch = if top != NONE {
                0x2580
            } else if bottom != NONE {
                0x2584
            } else {
                32
            };
            let fg = if top == NONE { bottom } else { top };
            let bg = if top != NONE { bottom } else { NONE };
            cells.data.push((ch, fg, bg));
        }
    }
    let (hc, hr) = ((hx + 0.5).floor() as i64, (hy / 2.0).floor() as i64);
    let direction = if frame.f < 0.0 { -1 } else { 1 };
    let ki = |n: f64| (n * k + 0.5).floor() as i64;
    let mut label = |x: i64, y: i64, text: &str, rgb: u32| {
        if 0 <= y && (y as usize) < rows {
            for (i, ch) in (x..).zip(text.chars()) {
                if 0 <= i && (i as usize) < w {
                    let idx = y as usize * w + i as usize;
                    if cells.data[idx].0 == 32 {
                        cells.data[idx] = (ch as u32, rgb, NONE);
                    }
                }
            }
        }
    };
    if frame.node == Node::Sleep {
        let z = ["z", "zZ", "zZz", ""][((t * 1.3).trunc() as i64).rem_euclid(4) as usize];
        label(hc + direction * ki(4.0), 0.max(hr - ki(2.0)), z, 0x9AA7B8);
    }
    if frame.anim == Anim::Happy {
        for n in 0..3 {
            let phase = (t * 1.6 + n as f64 * 0.9).rem_euclid(3.0).trunc() as i64;
            label(
                hc + direction * ki(4.0 + n as f64 * 3.0) + phase % 2,
                0.max(hr - phase * ki(1.0)),
                "♥",
                0xF4728B,
            );
        }
    }
    if frame.anim == Anim::Meow && ((t * 3.0).trunc() as i64).rem_euclid(3) != 2 {
        let x = if direction > 0 { hc + ki(5.0) } else { hc - ki(5.0) - 5 };
        label(x, 0.max(hr - ki(1.0)), "meow!", 0xE6E6E6);
    }
    if frame.anim == Anim::Eat
        && ((t * 3.0).trunc() as i64).rem_euclid(3) != 0
        && let Some((bx, _)) = frame.bowl
    {
        label(ki(bx) + ki(3.0), ((h as f64 - 1.0 - 9.0 * k) / 2.0).trunc() as i64, "nom", 0xC9A26B);
    }
    cells
}

pub fn raster(cols: f64, k: f64, name: &str, path: &Path, status: &mut StatusLine) -> (String, bool) {
    let nutrition = status.get(false).replacen(&format!(" {name} "), " ", 1);
    if status.dead {
        return (String::new(), false);
    }
    let w = clamp(cols, 40.0, 400.0);
    let k = fit_scale(w, k);
    let rows = (11.0 * k).ceil() as usize;
    let width = world_width(w, k);
    let t = now();
    let fr = state(read_pane(path, width).as_ref(), t, width, 0, 1.0);
    let cells = scene(&fr, w as usize, rows * 2, k, t);
    let data = base64::engine::general_purpose::STANDARD.encode(cells.to_bytes());
    let busy = !matches!(fr.anim, Anim::Idle | Anim::Still | Anim::Sleep) || fr.lift != 0.0 || fr.twist != 0.0;
    (format!("{} {rows}\n{name} {}\t{nutrition}\n{data}\n", w as i64, fr.caption), busy)
}

pub fn rows_text(layer: &Layer) -> String {
    let mut out = String::new();
    for r in 0..layer.h {
        let row = String::from_utf8_lossy(layer.row(r));
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

pub fn portrait(path: &Path) -> String {
    let (w, k) = (48usize, 0.8);
    let width = world_width(w as f64, k);
    let fr = state(read_pane(path, width).as_ref(), now(), width, 0, 1.0);
    let layer = pixels(&fr, w, (22.0 * k).ceil() as usize, k, None).0;
    let left = (0..layer.h).flat_map(|r| layer.row(r).iter().position(|&c| c != b' ')).min().unwrap_or(w);
    let emoji = |c: char| match c {
        ' ' => "　",
        'k' | 'K' | 'd' | 'D' | 't' | 'm' => "🟫",
        'e' | 'M' => "⬛",
        'w' | 'W' | 'V' => "⬜",
        'n' | 'p' | 'P' => "🟥",
        'a' => "🟩",
        'l' => "🟨",
        _ => "🟧",
    };
    let mut out = String::new();
    for row in rows_text(&layer).lines().filter(|r| !r.is_empty()) {
        out.extend(row.chars().skip(left).map(emoji));
        out.push('\n');
    }
    out
}
