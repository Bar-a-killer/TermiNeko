//! Ray-march the articulated cat into a grid of material characters.

use std::f64::consts::PI;

use super::appearance::Pattern;
use super::geometry::{BODY, EAR, HEAD, LEG, MUZZLE, NECK, Primitive, TAIL};
use super::poses::frac;

/// Material codes are ASCII letters; 32 (space) is empty.
pub struct Layer {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

impl Layer {
    pub fn new(w: usize, h: usize) -> Layer {
        Layer { w, h, data: vec![b' '; w * h] }
    }

    #[inline]
    pub fn get(&self, row: usize, col: usize) -> u8 {
        self.data[row * self.w + col]
    }

    #[inline]
    pub fn set(&mut self, row: usize, col: usize, v: u8) {
        self.data[row * self.w + col] = v;
    }

    pub fn row(&self, row: usize) -> &[u8] {
        &self.data[row * self.w..(row + 1) * self.w]
    }
}

/// Custom coat markings: pattern, chest, front, rear, tip (fractions of 1).
pub type Markings = Option<[f64; 5]>;

fn cone(q: &Primitive, x: f64, y: f64, z: f64) -> f64 {
    // Signed distance to a tapered capsule. Scale depth to flatten the torso.
    let (dx, dy, dz) = (q.bx - q.ax, q.by - q.ay, q.bz / q.zs - q.az / q.zs);
    let (px, py, pz) = (x - q.ax, y - q.ay, z / q.zs - q.az / q.zs);
    let length2 = dx * dx + dy * dy + dz * dz;
    if length2 < 1e-9 {
        return ((px * px + py * py + pz * pz).sqrt() - q.r1.max(q.r2)) * q.zs;
    }
    let inverse = 1.0 / length2;
    let dr = q.r1 - q.r2;
    let a2 = length2 - dr * dr;
    let along = px * dx + py * dy + pz * dz;
    let end = along - length2;
    let cross2 = (px * length2 - dx * along).powi(2) + (py * length2 - dy * along).powi(2) + (pz * length2 - dz * along).powi(2);
    let (y2, z2) = (along * along * length2, end * end * length2);
    let limit = (dr * dr).copysign(dr) * cross2;
    if 1f64.copysign(end) * a2 * z2 > limit {
        return ((cross2 + z2).sqrt() * inverse - q.r2) * q.zs;
    }
    if 1f64.copysign(along) * a2 * y2 < limit {
        return ((cross2 + y2).sqrt() * inverse - q.r1) * q.zs;
    }
    (((cross2 * a2 * inverse).max(0.0).sqrt() + along * dr) * inverse - q.r1) * q.zs
}

fn sdf(parts: &[Primitive], x: f64, y: f64, z: f64) -> (f64, usize) {
    let (mut distance, mut nearest, mut index) = (1e9f64, 1e9f64, 0usize);
    for (i, q) in parts.iter().enumerate() {
        let bound = ((x - q.center_x).powi(2) + (y - q.center_y).powi(2) + (z - q.center_z).powi(2)).sqrt() - q.radius;
        if bound > distance + q.blend && bound > nearest {
            continue;
        }
        let d = cone(q, x, y, z);
        if d < nearest {
            nearest = d;
            index = i;
        }
        let h = if q.blend != 0.0 {
            (q.blend - (distance - d).abs()).max(0.0) / q.blend
        } else {
            0.0
        };
        let adjustment = h * h * q.blend * 0.25;
        distance = distance.min(d) - adjustment;
    }
    (distance.max(-y), index)
}

fn normal(parts: &[Primitive], x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    let (mut nx, mut ny, mut nz) = (0.0, 0.0, 0.0);
    for (a, b, c) in [(1.0, -1.0, -1.0), (-1.0, -1.0, 1.0), (-1.0, 1.0, -1.0), (1.0, 1.0, 1.0)] {
        let d = sdf(parts, x + a * 0.04, y + b * 0.04, z + c * 0.04).0;
        nx += a * d;
        ny += b * d;
        nz += c * d;
    }
    let length = 1e-9f64.max((nx * nx + ny * ny + nz * nz).sqrt());
    (nx / length, ny / length, nz / length)
}

#[allow(clippy::too_many_arguments)]
fn face_material(x: f64, y: f64, z: f64, part: u8, eye: f64, mouth: f64, k: f64, custom: bool, pattern: i64) -> u8 {
    let fine = k >= 1.9;
    if fine && part == HEAD {
        let length = 1e-9f64.max((x * x + y * y + (z / 1.12).powi(2)).sqrt());
        let (ux, uy, uz) = (x / length, y / length, z / (1.12 * length));
        for side in [1.0, -1.0] {
            let length = (0.7f64.powi(2) + 0.2f64.powi(2) + 0.62f64.powi(2)).sqrt();
            let (ex, ey, ez) = (0.7 / length, 0.2 / length, side * 0.62 / length);
            if ux * ex + uy * ey + uz * ez < 0.8 {
                continue;
            }
            let length = (1.0 - ey * ey).sqrt();
            let (tx, ty, tz) = (-ex * ey / length, (1.0 - ey * ey) / length, -ez * ey / length);
            let (ax, ay, az) = (ux - ex, uy - ey, uz - ez);
            let dx = ax * (ey * tz - ez * ty) + ay * (ez * tx - ex * tz) + az * (ex * ty - ey * tx);
            let dy = ax * tx + ay * ty + az * tz;
            let opening = (1.0 - 2.0 * eye).clamp(0.0, 1.0);
            let ry = 0.25 * opening;
            if ry > 0.04 {
                let n = (dx / 0.2).powi(2) + (dy / ry).powi(2);
                if n <= 1.0 {
                    if k >= 3.2 {
                        if (dx + 0.06 * side).powi(2) + (dy - ry * 0.45).powi(2) < 0.05f64.powi(2) {
                            return b'w';
                        }
                        if n <= 0.72 && (dx / (0.06 + 0.04 * opening)).powi(2) + (dy / (ry * 0.85)).powi(2) > 1.0 {
                            return b'a';
                        }
                    }
                    return b'e';
                }
            } else {
                let xx = (dx / 0.22).clamp(-1.0, 1.0);
                let curve = if eye < 1.5 { -0.02 + 0.07 * xx * xx } else { 0.07 - 0.11 * xx * xx };
                if dx.abs() <= 0.22 && (dy - curve).abs() <= 0.035 + 0.25 / (k * 3.2) {
                    return b'e';
                }
            }
        }
    }
    if fine {
        if x > 3.3 && z.abs() < 0.42 && -0.55 + z.abs() * 0.8 < y && y < 0.15 {
            return b'n';
        }
        if mouth > 0.3 {
            let m = (mouth - 0.3) / 0.7;
            if x > 2.6 && -1.0 - 1.3 * m < y && y < -0.95 && z.abs() < 0.75 {
                return if y < -1.0 - 0.8 * m { b'p' } else { b'M' };
            }
        } else if x > 2.8 {
            let lw = 0.12 + 0.3 / k;
            if (z.abs() < lw * 0.8 && -1.15 < y && y < -0.6) || (0.05 < z.abs() && z.abs() < 0.9 && (y - (-1.3 + 1.4 * (z.abs() - 0.45).powi(2))).abs() < lw) {
                return b'm';
            }
        }
    }
    if !custom && part == MUZZLE {
        return if y > 0.0 && x < 3.4 { b'o' } else { b'w' };
    }
    if !custom && x > 0.7 && y < -0.9 {
        return b'w';
    }
    if pattern == Pattern::Points as i64 && (part == MUZZLE || (x > 0.7 && (y + 0.2).powi(2) + (z.abs() - 0.7).powi(2) < 6.0)) {
        return b'd';
    }
    if pattern == Pattern::Patches as i64 && z + 0.5 * y > 0.8 && x < 2.3 {
        return b'd';
    }
    if pattern == Pattern::Tabby as i64 && y > 1.6 && x > -1.5 && frac((z * 1.4 + 10.0) / 1.2) < 0.4 && z.abs() < 1.8 {
        return b'd';
    }
    b'o'
}

fn material(p: &[f64; 26], q: &Primitive, x: f64, y: f64, z: f64, k: f64, markings: &Markings) -> u8 {
    let custom = markings.is_some();
    let m = markings.unwrap_or([0.0; 5]);
    if q.part == BODY || q.part == NECK {
        let (ax, ay, bx, by) = if q.part == BODY { (p[0], p[1], p[3], p[4]) } else { (p[3], p[4], p[6], p[7]) };
        let length = 1e-6f64.max(((bx - ax).powi(2) + (by - ay).powi(2)).sqrt());
        let (dx, dy) = ((bx - ax) / length, (by - ay) / length);
        let along = (x - ax) * dx + (y - ay) * dy;
        let u = (along / length).clamp(0.0, 1.0);
        let offset = -(x - ax) * dy + (y - ay) * dx;
        if custom {
            let (pattern, chest) = (m[0] as i64, m[1]);
            let radius = if q.part == BODY { p[2] + (p[5] - p[2]) * u } else { 2.1 };
            let n = offset / radius;
            if chest > 0.0 && n < chest - 0.5 && (q.part == NECK || u > 1.0 - 0.72 * chest) {
                return b'w';
            }
            if q.part == BODY {
                if pattern == Pattern::Tabby as i64 && n > -0.3 && 0.08 < u && u < 0.85 && frac(along / 2.4) < 0.38 {
                    return b'd';
                }
                if pattern == Pattern::Spots as i64 {
                    let row = ((n + 1.0) * 2.0).floor();
                    let du = (frac(u * 3.0 + 0.5 * row) - 0.5) / 0.33;
                    let dv = (frac((n + 1.0) * 2.0) - 0.5) / 0.42;
                    if du * du + dv * dv < 1.0 {
                        return b'd';
                    }
                }
                if pattern == Pattern::Patches as i64 && (9.0 * u + 1.4 * n).cos() + (3.0 * n + z / radius).sin() > 0.35 {
                    return b'd';
                }
            }
            return b'o';
        }
        if q.part == NECK {
            return if offset < -0.5 { b'w' } else { b'o' };
        }
        let n = offset / (p[2] + (p[5] - p[2]) * u);
        if (n < -0.25 && u > 0.55) || n < -0.6 {
            return b'w';
        }
        if n > -0.3 && 0.08 < u && u < 0.85 && frac(along / 2.4) < 0.38 {
            return b'd';
        }
    } else if q.part == LEG {
        if custom {
            let height = if q.front { m[2] } else { m[3] };
            let distance = (x - q.paw_x).powi(2) + (y - q.paw_y).powi(2);
            if height > 0.0 && distance < (0.7 + 4.5 * height).powi(2) {
                return b'w';
            }
            return if m[0] as i64 == Pattern::Points as i64 && distance < 7.0 {
                b'd'
            } else {
                b'o'
            };
        }
        if (x - q.paw_x).powi(2) + (y - q.paw_y).powi(2) < 1.4f64.powi(2) {
            return b'w';
        }
    } else if q.part == TAIL {
        if custom {
            if m[4] > 0.0 && q.side + 0.125 > 1.0 - m[4] {
                return b'w';
            }
            let pattern = m[0] as i64;
            if pattern == Pattern::Points as i64 || (pattern == Pattern::Patches as i64 && q.side > 0.35) {
                return b'd';
            }
            let ringed = pattern == Pattern::Tabby as i64 || pattern == Pattern::Spots as i64;
            return if ringed && frac(q.side * 7.0) < 0.32 { b'd' } else { b'o' };
        }
        if q.side > 0.8 || frac(q.side * 7.0) < 0.32 {
            return b'd';
        }
    } else {
        let hk = p[8] / 3.2;
        let (dx, dy) = ((x - p[6]) / hk, (y - p[7]) / hk);
        let (xx, yy, zz) = (dx * p[9].cos() + dy * p[9].sin(), -dx * p[9].sin() + dy * p[9].cos(), z / hk);
        if q.part != EAR {
            let pattern = if custom { m[0] as i64 } else { Pattern::Tabby as i64 };
            return face_material(xx, yy, zz, q.part, p[24], p[25], k, custom, pattern);
        }
        let (ex, ey, ez) = (xx - 0.75, yy - 2.4, zz - q.side * 1.55);
        let u = ((ex * 0.25 + ey * 2.9 + ez * q.side * 0.45) / (0.25f64.powi(2) + 2.9f64.powi(2) + 0.45f64.powi(2))).clamp(0.0, 1.0);
        let radius = 1.15 + (0.18 - 1.15) * u;
        if ex - 0.25 * u > 0.1 && 0.1 < u && u < 0.85 && (ey - 2.9 * u).powi(2) + (ez - q.side * 0.45 * u).powi(2) < (radius * 0.6).powi(2) {
            return b'p';
        }
        if custom && m[0] as i64 == Pattern::Points as i64 {
            return b'd';
        }
    }
    b'o'
}

#[derive(Clone, Copy)]
struct View {
    th: f64,
    twist: f64,
    lo: f64,
    hi: f64,
    span: f64,
    ox: f64,
    oz: f64,
}

fn angle(x: f64, th: f64, twist: f64, lo: f64, span: f64) -> f64 {
    th + twist * (((x - lo) / span).clamp(0.0, 1.0) - 0.5)
}

fn spine_integral(x: f64, th: f64, twist: f64, lo: f64, hi: f64, span: f64) -> (f64, f64) {
    // Antiderivative of the spine direction measured from its hip end.
    let a = th - twist / 2.0;
    if x <= lo {
        return ((x - lo) * a.cos(), (x - lo) * a.sin());
    }
    let b = angle(x.min(hi), th, twist, lo, span);
    let length = x.min(hi) - lo;
    let (sx, sz) = if (b - a).abs() < 1e-9 {
        (length * a.cos(), length * a.sin())
    } else {
        ((b.sin() - a.sin()) * length / (b - a), (a.cos() - b.cos()) * length / (b - a))
    };
    let extra = (x - hi).max(0.0);
    (sx + extra * b.cos(), sz + extra * b.sin())
}

fn view(x: f64, z: f64, v: &View) -> (f64, f64) {
    if v.twist == 0.0 {
        return (x * v.th.cos() - z * v.th.sin(), x * v.th.sin() + z * v.th.cos());
    }
    let (sx, sz) = spine_integral(x, v.th, v.twist, v.lo, v.hi, v.span);
    let a = angle(x, v.th, v.twist, v.lo, v.span);
    (sx - v.ox - z * a.sin(), sz - v.oz + z * a.cos())
}

fn to_model(x: f64, z: f64, v: &View) -> (f64, f64) {
    let (mut xx, mut zz) = (x * v.th.cos() + z * v.th.sin(), -x * v.th.sin() + z * v.th.cos());
    if v.twist != 0.0 {
        for _ in 0..5 {
            let (sx, sz) = spine_integral(xx, v.th, v.twist, v.lo, v.hi, v.span);
            let a = angle(xx, v.th, v.twist, v.lo, v.span);
            let (dx, dz) = (x - sx + v.ox, z - sz + v.oz);
            xx += dx * a.cos() + dz * a.sin();
            zz = -dx * a.sin() + dz * a.cos();
        }
    }
    (xx, zz)
}

fn shade(base: u8, tone: usize) -> u8 {
    match base {
        b'o' => b"lost"[tone],
        b'd' => b"gdDD"[tone],
        b'w' => b"wwWV"[tone],
        b'p' if tone >= 2 => b'P',
        _ => base,
    }
}

#[allow(clippy::too_many_arguments)]
fn ray(parts: &[Primitive], p: &[f64; 26], k: f64, x: f64, y: f64, z0: f64, z1: f64, v: &View, markings: &Markings) -> (u8, f64) {
    let mut z = z1;
    for _ in 0..64 {
        if z <= z0 {
            break;
        }
        let (mx, mz) = to_model(x, z, v);
        let (d, index) = sdf(parts, mx, y, mz);
        if d < 0.015 {
            let base = material(p, &parts[index], mx, y, mz, k, markings);
            let (nx, ny, nz) = normal(parts, mx, y, mz);
            let a = angle(mx, v.th, v.twist, v.lo, v.span);
            let (vx, vz) = (nx * a.cos() - nz * a.sin(), nx * a.sin() + nz * a.cos());
            let mut ao = 0.0;
            for h in [0.5, 1.1] {
                ao += (h - sdf(parts, mx + nx * h, y + ny * h, mz + nz * h).0).max(0.0) / h;
            }
            let light = (-0.45 * vx + 0.8 * ny + 0.55 * vz) / (0.45f64.powi(2) + 0.8f64.powi(2) + 0.55f64.powi(2)).sqrt();
            let lum = 0.3 + 0.75 * light.max(0.0) + 0.15 * vz.max(0.0) - 0.35 * ao;
            let tone = if lum > 0.92 {
                0
            } else if lum > 0.55 {
                1
            } else if lum > 0.32 {
                2
            } else {
                3
            };
            return (shade(base, tone), z);
        }
        z -= d.max(0.01) * if v.twist != 0.0 { 0.75 } else { 0.9 };
    }
    (b' ', f64::NEG_INFINITY)
}

/// Draw the cat; returns the layer and the head's screen position.
#[allow(clippy::too_many_arguments)]
pub fn draw(parts: &[Primitive], p: &[f64; 26], w: usize, h: usize, k: f64, cx: f64, f: f64, lift: f64, twist: f64, markings: &Markings) -> (Layer, f64, f64) {
    let th = (1.0 - f.clamp(-1.0, 1.0)) * PI / 2.0;
    let (lo, hi) = (p[0].min(p[6]), p[0].max(p[6]));
    let span = 2f64.max(hi - lo);
    let (ox, oz) = spine_integral(0.0, th, twist, lo, hi, span);
    let v = View {
        th,
        twist,
        lo,
        hi,
        span,
        ox,
        oz,
    };
    let (px, ground, s) = (cx * k, h as f64 - 1.0 - lift * k, 0.9 * k);
    let (mut x0, mut z0, mut x1, mut z1, mut top) = (1e9f64, 1e9f64, -1e9f64, -1e9f64, -1e9f64);
    for q in parts {
        let r = q.r1.max(q.r2) / q.zs.min(1.0) + 0.6;
        top = top.max(q.ay.max(q.by) + q.r1.max(q.r2) + 0.6);
        for (x, z) in [(q.ax, q.az), (q.bx, q.bz)] {
            let (vx, vz) = view(x, z, &v);
            x0 = x0.min(vx - r);
            x1 = x1.max(vx + r);
            z0 = z0.min(vz - r);
            z1 = z1.max(vz + r);
        }
    }
    let (wi, hi_) = (w as i64, h as i64);
    let left = ((px + x0 * s).floor() as i64).max(0);
    let right = ((px + x1 * s).ceil() as i64).min(wi);
    let first = ((ground - top * s).floor() as i64).max(0);
    let mut layer = Layer::new(w, h);
    let mut depth = vec![f64::NEG_INFINITY; w * h];
    let mut hits = [0u8; 4];
    let samples = if k < 1.9 { 4 } else { 1 };
    for j in first..hi_ {
        for i in left..right {
            let mut n = 0usize;
            let mut best_depth = f64::NEG_INFINITY;
            for sample in 0..samples {
                let sx = if samples == 1 { 0.5 } else { 0.25 + 0.5 * (sample % 2) as f64 };
                let sy = if samples == 1 { 0.5 } else { 0.25 + 0.5 * (sample / 2) as f64 };
                let y = (ground - j as f64 - sy) / s;
                if y < -0.05 {
                    continue;
                }
                let (color, z) = ray(parts, p, k, (i as f64 + sx - px) / s, y, z0, z1, &v, markings);
                if color != b' ' {
                    hits[n] = color;
                    n += 1;
                    best_depth = best_depth.max(z);
                }
            }
            if n < if samples == 4 { 2 } else { 1 } {
                continue;
            }
            let mut best_count = 0;
            for a in 0..n {
                let count = (0..n).filter(|&b| hits[a] == hits[b]).count();
                if count > best_count {
                    best_count = count;
                    layer.set(j as usize, i as usize, hits[a]);
                }
            }
            depth[j as usize * w + i as usize] = best_depth;
        }
    }
    let radius = 1i64.max((k * 0.55 + 0.5).floor() as i64);
    for j in (first - radius).max(0)..hi_ {
        for i in (left - radius).max(0)..wi.min(right + radius) {
            let here = depth[j as usize * w + i as usize];
            let mut outlined = false;
            for dy in -radius..=radius {
                let yy = j + dy;
                if !(0..hi_).contains(&yy) {
                    continue;
                }
                let reach = radius - dy.abs();
                for xx in (i - reach).max(0)..wi.min(i + reach + 1) {
                    if depth[yy as usize * w + xx as usize] > here + 1.6 {
                        layer.set(j as usize, i as usize, if here == f64::NEG_INFINITY { b'k' } else { b'K' });
                        outlined = true;
                        break;
                    }
                }
                if outlined {
                    break;
                }
            }
        }
    }
    let hk = p[8] / 3.2;
    if k < 1.9 {
        for (index, (x, y, z)) in [(3.75, -0.3, 0.0), (3.4, -1.3, 0.0), (1.7, 0.6, 1.55), (1.7, 0.6, -1.55)]
            .into_iter()
            .enumerate()
        {
            let mx = p[6] + hk * (x * p[9].cos() - y * p[9].sin());
            let my = p[7] + hk * (x * p[9].sin() + y * p[9].cos());
            let (vx, vz) = view(mx, z * hk, &v);
            let (i, j) = ((px + vx * s).floor() as i64, (ground - my * s).floor() as i64);
            if !((0..wi).contains(&i) && (0..hi_).contains(&j)) {
                continue;
            }
            let (iu, ju) = (i as usize, j as usize);
            if matches!(layer.get(ju, iu), b' ' | b'k') {
                continue;
            }
            if index < 2 {
                if (depth[ju * w + iu] - vz).abs() < 1.2 && (index == 0 || p[25] > 0.35) {
                    layer.set(ju, iu, if index == 0 { b'n' } else { b'p' });
                }
            } else {
                let a = angle(p[6], th, twist, lo, span);
                if 0.7 * a.sin() + 0.62f64.copysign(z) * a.cos() < 0.05 {
                    continue;
                }
                layer.set(ju, iu, b'e');
                if p[24] < 0.5 {
                    if ju > 0 {
                        layer.set(ju - 1, iu, b'e');
                    }
                } else {
                    let center = view(p[6] - hk * 0.6 * p[9].sin(), 0.0, &v).0;
                    let side = i + if i as f64 > px + center * s { 1 } else { -1 };
                    if (0..wi).contains(&side) {
                        layer.set(ju, side as usize, b'e');
                    }
                }
            }
        }
    }
    let head_x = px + view(p[6], 0.0, &v).0 * s;
    (layer, head_x, ground - p[7] * s)
}
