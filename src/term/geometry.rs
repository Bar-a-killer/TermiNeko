//! Build the cat's rounded cones from a pose, with IK for the four legs.

use super::cplx::{C, I, c};
use super::poses::{Pose, clamp01};

pub const BODY: u8 = 0;
pub const NECK: u8 = 1;
pub const HEAD: u8 = 2;
pub const MUZZLE: u8 = 3;
pub const EAR: u8 = 4;
pub const LEG: u8 = 5;
pub const TAIL: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Primitive {
    pub ax: f64,
    pub ay: f64,
    pub az: f64,
    pub bx: f64,
    pub by: f64,
    pub bz: f64,
    pub r1: f64,
    pub r2: f64,
    pub zs: f64,
    pub blend: f64,
    pub side: f64,
    pub paw_x: f64,
    pub paw_y: f64,
    pub center_x: f64,
    pub center_y: f64,
    pub center_z: f64,
    pub radius: f64,
    pub part: u8,
    pub front: bool,
}

pub fn joint(a: C, b: C, upper: f64, lower: f64, bend: f64) -> C {
    let delta = b - a;
    let length = delta.abs().max(1e-6);
    let direction = delta * (1.0 / length);
    if length >= upper + lower - 1e-6 {
        return a + direction * (length * upper / (upper + lower));
    }
    let along = (upper * upper - lower * lower + length * length) / (2.0 * length);
    let mut normal = direction * I;
    if normal.re * bend < 0.0 {
        normal = -normal;
    }
    a + direction * along + normal * (upper * upper - along * along).max(0.0).sqrt()
}

struct Builder {
    parts: Vec<Primitive>,
}

impl Builder {
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, a: C, z0: f64, b: C, z1: f64, r1: f64, r2: f64, zs: f64, blend: f64, part: u8, side: f64, paw: C, front: bool) {
        let center = (a + b) / 2.0;
        let dist = ((a.re - b.re).powi(2) + (a.im - b.im).powi(2) + (z0 - z1).powi(2)).sqrt();
        let radius = dist / 2.0 + r1.max(r2) / zs.min(1.0);
        self.parts.push(Primitive {
            ax: a.re,
            ay: a.im,
            az: z0,
            bx: b.re,
            by: b.im,
            bz: z1,
            r1,
            r2,
            zs,
            blend,
            side,
            paw_x: paw.re,
            paw_y: paw.im,
            center_x: center.re,
            center_y: center.im,
            center_z: (z0 + z1) / 2.0,
            radius,
            part,
            front,
        });
    }
}

pub fn primitives(p: &Pose) -> Vec<Primitive> {
    let mut b = Builder { parts: Vec::with_capacity(48) };
    let hk = p.head_r / 3.2;
    let rotation = C::cis(p.tilt);
    let head = |xy: C| p.head + (xy * hk) * rotation;
    let zero = C::default();

    b.add(p.hip, 0.0, p.chest, 0.0, p.hip_r, p.chest_r, 0.82, 0.0, BODY, 0.0, zero, false);
    b.add(p.chest, 0.0, p.head, 0.0, 2.1, 1.9, 0.9, 0.9, NECK, 0.0, zero, false);
    b.add(p.head, 0.0, p.head, 0.0, p.head_r, p.head_r, 1.12, 0.8, HEAD, 0.0, zero, false);
    let cheek = head(c(1.0, -0.9));
    for side in [1.0, -1.0] {
        b.add(
            cheek,
            side * 1.5 * hk,
            cheek - 0.6 + c(0.0, 0.2),
            side * 1.7 * hk,
            1.75 * hk,
            1.5 * hk,
            1.0,
            0.9,
            HEAD,
            0.0,
            zero,
            false,
        );
    }
    b.add(
        head(c(2.5, -0.9)),
        0.0,
        head(c(3.4, -0.1)),
        0.0,
        1.45 * hk,
        0.9 * hk,
        0.85,
        0.7,
        MUZZLE,
        0.0,
        zero,
        false,
    );
    b.add(
        head(c(2.2, 1.0)),
        0.0,
        head(c(3.4, -0.1)),
        0.0,
        0.9 * hk,
        0.7 * hk,
        0.9,
        0.7,
        MUZZLE,
        0.0,
        zero,
        false,
    );
    for side in [1.0, -1.0] {
        b.add(
            head(c(0.75, 2.4)),
            side * 1.55 * hk,
            head(c(1.0, 5.3)),
            side * 2.0 * hk,
            1.15 * hk,
            0.18 * hk,
            1.0,
            0.25,
            EAR,
            side,
            zero,
            false,
        );
    }
    for (side, paw) in [(1.0, p.fnp), (-1.0, p.ffp)] {
        let (z, zs) = (side * 1.15, side * (1.15 - 0.25));
        let s = clamp01((paw.im - 0.6) / 1.2);
        let wrist = paw + c(0.55 * s, 0.95 - 0.25 * s);
        let shoulder = p.chest + 0.7 + c(0.0, -0.5);
        let withers = p.chest + c(-0.6, p.chest_r * 0.8);
        let elbow = joint(shoulder, wrist, 3.0, 3.2, -1.0);
        b.add(withers, zs * 0.7, shoulder, zs, 1.15, 1.25, 1.0, 1.0, LEG, side, paw, true);
        b.add(shoulder, zs, elbow, z, 1.2, 0.85, 1.0, 0.7, LEG, side, paw, true);
        b.add(elbow, z, wrist, z, 0.74, 0.62, 1.0, 0.3, LEG, side, paw, true);
        b.add(wrist, z, paw, z, 0.7, 0.72, 1.0, 0.3, LEG, side, paw, true);
    }
    for (side, paw) in [(1.0, p.bnp), (-1.0, p.bfp)] {
        let z = side * 1.45;
        let hock = paw + p.hock;
        let knee = joint(p.hip + 0.5 + c(0.0, -0.4), hock, 3.3, 2.9, 1.0);
        let haunch = p.hip + c(0.2, p.hip_r * 0.45);
        b.add(haunch, z * 0.8, knee, z, 2.05, 1.05, 1.0, 1.0, LEG, side, paw, false);
        b.add(knee, z, hock, z, 0.78, 0.55, 1.0, 0.3, LEG, side, paw, false);
        b.add(hock, z, paw, z, 0.55, 0.66, 1.0, 0.3, LEG, side, paw, false);
    }
    for (z, paw, front) in [(1.15, p.fnp, true), (-1.15, p.ffp, true), (1.45, p.bnp, false), (-1.45, p.bfp, false)] {
        let center = paw + c(0.35, 0.15);
        b.add(center - 0.3, z, center + 0.3, z, 0.85, 0.85, 1.0, 0.3, LEG, 0.0, paw, front);
    }
    let wrap = clamp01((p.tail_t.re - p.hip.re) / 4.0) * 2.9;
    let base = p.hip + c(-p.hip_r * 0.85, 0.4);
    let curve: Vec<C> = (0..13)
        .map(|i| {
            let u = i as f64 / 12.0;
            base * (1.0 - u).powi(2) + p.tail_c * (2.0 * u * (1.0 - u)) + p.tail_t * (u * u)
        })
        .collect();
    for i in 0..8 {
        let (a, bb) = (i as f64 / 8.0, (i + 1) as f64 / 8.0);
        b.add(
            curve[(a * 12.0 + 0.5).floor() as usize],
            wrap * a * a,
            curve[(bb * 12.0 + 0.5).floor() as usize],
            wrap * bb * bb,
            1.0 - 0.28 * a,
            1.0 - 0.28 * bb,
            1.0,
            if i == 0 { 0.6 } else { 0.05 },
            TAIL,
            a,
            zero,
            false,
        );
    }
    b.parts
}
