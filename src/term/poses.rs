//! 2-D skeleton in model units. Complex coordinates point forward and up.

use std::f64::consts::PI;

use super::cplx::{C, I, c};

pub fn clamp(value: f64, low: f64, high: f64) -> f64 {
    low.max(value.min(high))
}

pub fn clamp01(value: f64) -> f64 {
    clamp(value, 0.0, 1.0)
}

pub fn smooth(u: f64) -> f64 {
    let u = clamp01(u);
    u * u * (3.0 - 2.0 * u)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub hip: C,
    pub hip_r: f64,
    pub chest: C,
    pub chest_r: f64,
    pub head: C,
    pub head_r: f64,
    pub tilt: f64,
    pub fnp: C,
    pub ffp: C,
    pub bnp: C,
    pub bfp: C,
    pub hock: C,
    pub tail_c: C,
    pub tail_t: C,
    pub eye: f64,
    pub mouth: f64,
}

pub const POSE_LEN: usize = 26;

impl Pose {
    pub fn array(&self) -> [f64; POSE_LEN] {
        let p = self;
        [
            p.hip.re,
            p.hip.im,
            p.hip_r,
            p.chest.re,
            p.chest.im,
            p.chest_r,
            p.head.re,
            p.head.im,
            p.head_r,
            p.tilt,
            p.fnp.re,
            p.fnp.im,
            p.ffp.re,
            p.ffp.im,
            p.bnp.re,
            p.bnp.im,
            p.bfp.re,
            p.bfp.im,
            p.hock.re,
            p.hock.im,
            p.tail_c.re,
            p.tail_c.im,
            p.tail_t.re,
            p.tail_t.im,
            p.eye,
            p.mouth,
        ]
    }

    pub fn from_slice(a: &[f64]) -> Option<Pose> {
        if a.len() != POSE_LEN || !a.iter().all(|v| v.is_finite()) {
            return None;
        }
        let z = |i: usize| c(a[i], a[i + 1]);
        Some(Pose {
            hip: z(0),
            hip_r: a[2],
            chest: z(3),
            chest_r: a[5],
            head: z(6),
            head_r: a[8],
            tilt: a[9],
            fnp: z(10),
            ffp: z(12),
            bnp: z(14),
            bfp: z(16),
            hock: z(18),
            tail_c: z(20),
            tail_t: z(22),
            eye: a[24],
            mouth: a[25],
        })
    }
}

pub fn mix(a: &Pose, b: &Pose, u: f64) -> Pose {
    if u <= 0.0 {
        return *a;
    }
    if u >= 1.0 {
        return *b;
    }
    let (x, y) = (a.array(), b.array());
    let mut out = [0.0; POSE_LEN];
    for i in 0..POSE_LEN {
        out[i] = x[i] + (y[i] - x[i]) * u;
    }
    let mut p = Pose::from_slice(&out).unwrap_or(*a);
    p.eye = if u < 0.5 { a.eye } else { b.eye };
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Node {
    Stand,
    Sit,
    Loaf,
    Sleep,
    Eat,
    Crouch,
    Air,
    Stretch,
    Groom,
    Yawn,
    Happy,
    Meow,
}

pub const NODES: [Node; 12] = [
    Node::Stand,
    Node::Sit,
    Node::Loaf,
    Node::Sleep,
    Node::Eat,
    Node::Crouch,
    Node::Air,
    Node::Stretch,
    Node::Groom,
    Node::Yawn,
    Node::Happy,
    Node::Meow,
];

impl Node {
    pub fn index(self) -> usize {
        NODES.iter().position(|n| *n == self).unwrap()
    }

    pub fn name(self) -> &'static str {
        match self {
            Node::Stand => "Stand",
            Node::Sit => "Sit",
            Node::Loaf => "Loaf",
            Node::Sleep => "Sleep",
            Node::Eat => "Eat",
            Node::Crouch => "Crouch",
            Node::Air => "Air",
            Node::Stretch => "Stretch",
            Node::Groom => "Groom",
            Node::Yawn => "Yawn",
            Node::Happy => "Happy",
            Node::Meow => "Meow",
        }
    }

    pub fn from_name(name: &str) -> Option<Node> {
        NODES.iter().copied().find(|n| n.name() == name)
    }

    pub fn key(self) -> Pose {
        key(self)
    }
}

#[allow(clippy::too_many_arguments)]
const fn pose(
    hip: C,
    hip_r: f64,
    chest: C,
    chest_r: f64,
    head: C,
    head_r: f64,
    tilt: f64,
    fnp: C,
    ffp: C,
    bnp: C,
    bfp: C,
    hock: C,
    tail_c: C,
    tail_t: C,
) -> Pose {
    Pose {
        hip,
        hip_r,
        chest,
        chest_r,
        head,
        head_r,
        tilt,
        fnp,
        ffp,
        bnp,
        bfp,
        hock,
        tail_c,
        tail_t,
        eye: 0.0,
        mouth: 0.0,
    }
}

pub const SIT: Pose = pose(
    c(-3.0, 4.0),
    4.0,
    c(1.0, 9.0),
    2.7,
    c(2.4, 13.9),
    3.4,
    0.05,
    c(3.9, 0.6),
    c(2.8, 0.6),
    c(0.9, 0.6),
    c(-0.1, 0.6),
    c(-4.2, 0.3),
    c(-9.5, -1.2),
    c(5.4, 0.8),
);
pub const STAND: Pose = pose(
    c(-5.0, 8.1),
    2.75,
    c(3.8, 8.3),
    2.85,
    c(8.4, 12.3),
    3.4,
    0.0,
    c(4.8, 0.6),
    c(3.2, 0.6),
    c(-5.4, 0.6),
    c(-6.8, 0.6),
    c(-1.4, 2.6),
    c(-11.0, 8.0),
    c(-11.5, 14.0),
);
pub const LOAF: Pose = pose(
    c(-3.6, 3.2),
    3.1,
    c(3.0, 3.3),
    3.0,
    c(6.8, 6.8),
    3.4,
    0.0,
    c(6.0, 0.6),
    c(5.0, 0.6),
    c(-1.2, 0.6),
    c(-2.2, 0.6),
    c(-3.0, 0.2),
    c(-9.0, -1.0),
    c(1.5, 0.7),
);
pub const SLEEP: Pose = Pose {
    eye: 1.0,
    ..pose(
        c(-3.4, 3.1),
        3.2,
        c(2.6, 3.0),
        3.0,
        c(5.6, 4.0),
        3.4,
        -0.3,
        c(5.4, 0.6),
        c(4.4, 0.6),
        c(-1.2, 0.6),
        c(-2.2, 0.6),
        c(-3.0, 0.2),
        c(-9.0, -1.5),
        c(6.0, 1.0),
    )
};
pub const EAT: Pose = Pose {
    eye: 1.0,
    ..pose(
        c(-5.0, 7.4),
        3.0,
        c(3.6, 6.6),
        3.0,
        c(9.6, 8.75),
        3.4,
        -0.50,
        c(5.4, 0.6),
        c(3.8, 0.6),
        c(-5.4, 0.6),
        c(-6.8, 0.6),
        c(-1.4, 2.6),
        c(-11.0, 9.0),
        c(-12.5, 13.0),
    )
};
pub const EAT_LOW: Pose = Pose {
    head: c(9.6, 6.6),
    tilt: -0.68,
    ..EAT
};
pub const CROUCH: Pose = pose(
    c(-4.6, 5.0),
    3.1,
    c(3.6, 4.6),
    3.0,
    c(8.2, 7.8),
    3.4,
    0.05,
    c(6.0, 0.6),
    c(4.6, 0.6),
    c(-4.0, 0.6),
    c(-5.2, 0.6),
    c(-3.4, 1.2),
    c(-10.0, 4.5),
    c(-14.0, 5.5),
);
pub const AIR: Pose = pose(
    c(-5.4, 8.2),
    3.0,
    c(4.6, 8.8),
    3.0,
    c(9.4, 12.2),
    3.4,
    0.15,
    c(8.6, 6.4),
    c(7.4, 5.6),
    c(-10.6, 4.6),
    c(-9.6, 4.0),
    c(1.6, 1.4),
    c(-11.5, 9.5),
    c(-15.0, 11.0),
);
pub const STRETCH: Pose = Pose {
    eye: 1.0,
    mouth: 0.8,
    ..pose(
        c(-4.6, 8.2),
        3.0,
        c(3.4, 4.0),
        2.8,
        c(8.2, 6.2),
        3.4,
        0.3,
        c(10.0, 0.6),
        c(8.6, 0.6),
        c(-5.0, 0.6),
        c(-6.2, 0.6),
        c(-0.8, 3.0),
        c(-9.0, 13.0),
        c(-6.5, 16.0),
    )
};
pub const GROOM: Pose = Pose {
    head: c(3.3, 13.2),
    tilt: -0.45,
    fnp: c(6.4, 11.4),
    eye: 1.0,
    ..SIT
};
pub const YAWN: Pose = Pose {
    head: c(2.4, 13.8),
    tilt: 0.4,
    mouth: 1.0,
    eye: 1.0,
    ..SIT
};
pub const HAPPY: Pose = Pose {
    head: c(2.8, 13.4),
    tilt: 0.15,
    eye: 2.0,
    ..SIT
};
pub const MEOW: Pose = Pose { tilt: 0.3, mouth: 0.7, ..SIT };

pub fn key(node: Node) -> Pose {
    match node {
        Node::Stand => STAND,
        Node::Sit => SIT,
        Node::Loaf => LOAF,
        Node::Sleep => SLEEP,
        Node::Eat => EAT,
        Node::Crouch => CROUCH,
        Node::Air => AIR,
        Node::Stretch => STRETCH,
        Node::Groom => GROOM,
        Node::Yawn => YAWN,
        Node::Happy => HAPPY,
        Node::Meow => MEOW,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Anim {
    Still,
    Walk,
    Run,
    Turn,
    Sleep,
    Eat,
    Groom,
    Happy,
    Meow,
    Lick,
    Wiggle,
    Idle,
}

impl Anim {
    pub fn name(self) -> &'static str {
        match self {
            Anim::Still => "Still",
            Anim::Walk => "Walk",
            Anim::Run => "Run",
            Anim::Turn => "Turn",
            Anim::Sleep => "Sleep",
            Anim::Eat => "Eat",
            Anim::Groom => "Groom",
            Anim::Happy => "Happy",
            Anim::Meow => "Meow",
            Anim::Lick => "Lick",
            Anim::Wiggle => "Wiggle",
            Anim::Idle => "Idle",
        }
    }

    pub fn from_name(name: &str) -> Option<Anim> {
        [
            Anim::Still,
            Anim::Walk,
            Anim::Run,
            Anim::Turn,
            Anim::Sleep,
            Anim::Eat,
            Anim::Groom,
            Anim::Happy,
            Anim::Meow,
            Anim::Lick,
            Anim::Wiggle,
            Anim::Idle,
        ]
        .into_iter()
        .find(|a| a.name() == name)
    }
}

/// Python 的 `x % 1`（結果和除數同號）。
pub fn frac(x: f64) -> f64 {
    x.rem_euclid(1.0)
}

pub fn special(p: &Pose, anim: Anim, t: f64, distance: f64) -> Pose {
    let mut p = *p;
    match anim {
        Anim::Walk | Anim::Run => {
            let run = anim == Anim::Run;
            let (stride, duty, height) = if run { (11.0, 0.38, 1.6) } else { (7.5, 0.62, 1.25) };
            let cycle = distance / stride;
            let offsets = if run { [0.0, 0.55, 0.1, 0.45] } else { [0.0, 0.25, 0.5, 0.75] };
            // bnp, fnp, bfp, ffp
            for (i, offset) in offsets.into_iter().enumerate() {
                let phase = frac(cycle + offset);
                let reach = stride * duty / 2.0;
                let front = i == 1 || i == 3;
                let delta = if phase < duty {
                    C::from(reach * (1.0 - 2.0 * phase / duty))
                } else {
                    let swing = (phase - duty) / (1.0 - duty);
                    let arc = (PI * swing).sin();
                    c(
                        -reach + 2.0 * reach * smooth(swing) - if front { 0.5 * arc } else { 0.0 },
                        height * arc.powf(0.8) * if front { 1.0 } else { 0.85 },
                    )
                };
                match i {
                    0 => p.bnp += delta,
                    1 => p.fnp += delta,
                    2 => p.bfp += delta,
                    _ => p.ffp += delta,
                }
            }
            let w = cycle * 2.0 * PI;
            if run {
                p.chest += c(w.cos(), 0.5 * (w - 0.9).sin() - 0.5);
                p.hip += c(-0.7 * w.cos(), 0.5 * (w + 0.6).sin() - 0.7);
                p.head += c(0.8 * w.cos(), 0.25 * (w - 0.9).sin() - 0.8);
                p.tilt -= 0.1;
                p.tail_t += c(-2.5 + 0.6 * w.sin(), -2.5);
            } else {
                p.hip += I * (0.16 * (2.0 * w).cos());
                p.chest += I * (0.28 * (2.0 * w + PI / 2.0).cos() - 0.2);
                p.head += c(-0.2, 0.06 * (2.0 * w + PI / 2.0).cos() - 1.1);
                p.tilt -= 0.12;
                p.tail_t += 0.7 * (w / 2.0).sin();
                p.tail_c += I * (0.3 * w.sin());
            }
        }
        Anim::Turn => {
            let up = (PI * frac(distance)).sin();
            let even = (distance.floor() as i64).rem_euclid(2) == 0;
            let sitting = p.hip.im < 5.5;
            let lift = c(0.4, 1.8) * up;
            if even {
                p.fnp += lift;
                if !sitting {
                    p.bfp += lift;
                }
            } else {
                p.ffp += lift;
                if !sitting {
                    p.bnp += lift;
                }
            }
            p.hip += I * (up * if sitting { 0.25 } else { 0.3 });
            p.chest += I * (up * if sitting { 0.2 } else { 0.35 });
            if !sitting {
                p.head += I * (0.2 * up);
            }
            p.tail_t += 0.8 * (distance * PI / 2.0).sin();
        }
        Anim::Sleep => {
            p.hip_r += 0.15 * (t * 1.4).sin();
            p.chest_r += 0.12 * (t * 1.4).sin();
            p.eye = 1.0;
        }
        Anim::Eat => {
            p.head += I * (0.45 * (t * 7.0).sin());
            p.mouth = if (t * 7.0).sin() > 0.0 { 0.5 } else { 0.0 };
            p.eye = 1.0;
        }
        Anim::Groom => {
            p.fnp += c(0.5, 0.6) * (t * 6.0).sin();
            p.tilt += 0.1 * (t * 6.0).sin();
            p.mouth = if (t * 6.0).sin() > 0.2 { 0.5 } else { 0.0 };
            p.eye = 1.0;
        }
        Anim::Happy => {
            p.head += 0.35 * (t * 3.5).sin();
            p.tilt += 0.08 * (t * 3.5).sin();
            p.eye = 2.0;
            p.tail_t += 0.8 * (t * 5.0).sin();
        }
        Anim::Meow => {
            p.mouth = 0.6 + 0.4 * (t * 5.0).sin().abs();
        }
        Anim::Lick => {
            p.mouth = if ((t * 6.0).trunc() as i64).rem_euclid(2) == 0 { 0.5 } else { 0.0 };
            p.eye = 2.0;
        }
        Anim::Wiggle => {
            p.hip += 0.45 * (t * 14.0).sin();
            p.tail_t += I * (0.8 * (t * 9.0).sin());
        }
        Anim::Idle => {
            let look = (t * 0.45).sin() * (t * 0.17 + 1.0).sin();
            p.tilt += 0.18 * look;
            p.head += 0.25 * look;
        }
        Anim::Still => {}
    }
    p
}

pub fn common(p: &Pose, t: f64) -> Pose {
    let blink = p.eye < 0.5 && ((t * 4.0).trunc() as i64).max(0) % 23 == 0;
    Pose {
        chest_r: p.chest_r + 0.08 * (t * 2.2).sin(),
        tail_t: p.tail_t + 0.9 * (t * 1.1).sin(),
        tail_c: p.tail_c + 0.4 * (t * 1.1 - 0.7).sin(),
        eye: if blink { 1.0 } else { p.eye },
        ..*p
    }
}
