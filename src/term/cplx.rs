//! A minimal complex number: model coordinates point forward (re) and up (im).

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct C {
    pub re: f64,
    pub im: f64,
}

pub const fn c(re: f64, im: f64) -> C {
    C { re, im }
}

pub const I: C = c(0.0, 1.0);

impl C {
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// `cmath.exp(1j * angle)`
    pub fn cis(angle: f64) -> C {
        c(angle.cos(), angle.sin())
    }
}

impl From<f64> for C {
    fn from(re: f64) -> C {
        c(re, 0.0)
    }
}

impl Add for C {
    type Output = C;
    fn add(self, o: C) -> C {
        c(self.re + o.re, self.im + o.im)
    }
}

impl Add<f64> for C {
    type Output = C;
    fn add(self, o: f64) -> C {
        c(self.re + o, self.im)
    }
}

impl AddAssign for C {
    fn add_assign(&mut self, o: C) {
        *self = *self + o;
    }
}

impl AddAssign<f64> for C {
    fn add_assign(&mut self, o: f64) {
        self.re += o;
    }
}

impl Sub for C {
    type Output = C;
    fn sub(self, o: C) -> C {
        c(self.re - o.re, self.im - o.im)
    }
}

impl Sub<f64> for C {
    type Output = C;
    fn sub(self, o: f64) -> C {
        c(self.re - o, self.im)
    }
}

impl SubAssign for C {
    fn sub_assign(&mut self, o: C) {
        *self = *self - o;
    }
}

impl Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        c(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
}

impl Mul<f64> for C {
    type Output = C;
    fn mul(self, o: f64) -> C {
        c(self.re * o, self.im * o)
    }
}

impl Mul<C> for f64 {
    type Output = C;
    fn mul(self, o: C) -> C {
        o * self
    }
}

impl Div<f64> for C {
    type Output = C;
    fn div(self, o: f64) -> C {
        c(self.re / o, self.im / o)
    }
}

impl Neg for C {
    type Output = C;
    fn neg(self) -> C {
        c(-self.re, -self.im)
    }
}
