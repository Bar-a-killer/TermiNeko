//! Number formatting and rounding that match the conventions of the saved data and messages.

/// Round half to even at `digits` decimals using the exact binary value of `x`.
pub fn round_to(x: f64, digits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// Round half to even to the nearest integer.
pub fn round_int(x: f64) -> f64 {
    x.round_ties_even()
}

/// `%g` formatting with six significant digits.
pub fn g(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let precision = 6usize;
    let sci = format!("{:.*e}", precision - 1, x);
    let (mantissa, exponent) = sci.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if exponent < -4 || exponent >= precision as i32 {
        let mantissa = strip(mantissa);
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exponent.abs())
    } else {
        let decimals = (precision as i32 - 1 - exponent).max(0) as usize;
        strip(&format!("{x:.decimals$}")).to_string()
    }
}

fn strip(s: &str) -> &str {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
}

/// JSON-style float rendering (shortest round-trip, always with a decimal point or exponent).
pub fn repr(x: f64) -> String {
    serde_json::to_string(&x).unwrap_or_else(|_| "null".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_format() {
        assert_eq!(g(1.2), "1.2");
        assert_eq!(g(0.0), "0");
        assert_eq!(g(1e9), "1e+09");
        assert_eq!(g(6.0), "6");
        assert_eq!(g(0.73), "0.73");
        assert_eq!(g(720.0), "720");
        assert_eq!(g(12.5), "12.5");
        assert_eq!(g(0.0001), "0.0001");
        assert_eq!(g(0.00001), "1e-05");
        assert_eq!(g(149.9), "149.9");
    }

    #[test]
    fn rounding() {
        assert_eq!(round_to(2.675, 2), 2.67);
        assert_eq!(round_to(0.125, 2), 0.12);
        assert_eq!(round_int(2.5), 2.0);
        assert_eq!(round_int(3.5), 4.0);
    }
}
