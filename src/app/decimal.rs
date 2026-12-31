//! Exact decimal arithmetic for values the servers send as text or JSON numbers. Going through `f64`
//! would change large integers and long fractions.

use num_bigint::{BigInt, Sign};
use std::cmp::Ordering;
use std::fmt;

/// `mantissa` × 10^-`scale`.
#[derive(Clone, Debug, Default)]
pub struct Decimal {
    mantissa: BigInt,
    scale: u32,
}

/// Beyond this an exponent is no number a person works with, but a way to use up the memory.
const LARGEST_EXPONENT: i64 = 400;

fn power_of_ten(exponent: u32) -> BigInt {
    BigInt::from(10).pow(exponent)
}

impl Decimal {
    /// `None` for anything that is not a plain or scientific number, such as `NaN`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (digits, exponent) = match text.split_once(['e', 'E']) {
            Some((digits, exponent)) => (digits, exponent.parse::<i64>().ok()?),
            None => (text, 0),
        };
        let (negative, digits) = match digits.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, digits.strip_prefix('+').unwrap_or(digits)),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let all = [whole, fraction].concat();
        if all.is_empty() || !all.bytes().all(|b| b.is_ascii_digit()) || exponent.abs() > LARGEST_EXPONENT {
            return None;
        }
        let mut mantissa: BigInt = all.parse().ok()?;
        if negative {
            mantissa = -mantissa;
        }
        let scale = i64::try_from(fraction.len()).ok()? - exponent;
        Some(match u32::try_from(scale) {
            Ok(scale) => Self { mantissa, scale },
            Err(_) => Self { mantissa: mantissa * power_of_ten(u32::try_from(-scale).ok()?), scale: 0 },
        })
    }

    /// The number in a cell. Text counts only where the column says that it holds numbers.
    pub fn of_cell(value: &serde_json::Value, numeric_column: bool) -> Option<Self> {
        match value {
            serde_json::Value::Number(number) => Self::parse(&number.to_string()),
            serde_json::Value::String(text) if numeric_column => Self::parse(text),
            _ => None,
        }
    }

    fn at_scale(&self, scale: u32) -> BigInt {
        &self.mantissa * power_of_ten(scale - self.scale)
    }

    pub fn add(&self, other: &Self) -> Self {
        let scale = self.scale.max(other.scale);
        Self { mantissa: self.at_scale(scale) + other.at_scale(scale), scale }
    }

    pub fn subtract(&self, other: &Self) -> Self {
        self.add(&Self { mantissa: -&other.mantissa, scale: other.scale })
    }

    pub fn absolute(&self) -> Self {
        Self { mantissa: self.mantissa.magnitude().clone().into(), scale: self.scale }
    }

    /// Divided by a count, rounded half away from zero to at least six decimals.
    pub fn divided_by(&self, count: usize) -> Self {
        let scale = self.scale.max(6);
        let count = BigInt::from(count.max(1));
        let doubled: BigInt = self.at_scale(scale) * 2;
        let half = if doubled.sign() == Sign::Minus { -count.clone() } else { count.clone() };
        Self { mantissa: (doubled + half) / (count * 2i32), scale }
    }

    /// The number times 10^`decimals`, if that is whole and not too large.
    pub fn scaled(&self, decimals: u32) -> Option<i64> {
        (self.scale <= decimals).then(|| self.at_scale(decimals))?.try_into().ok()
    }

    pub fn is_zero(&self) -> bool {
        self.mantissa.sign() == Sign::NoSign
    }

    /// With at most this many decimals.
    pub fn rounded(&self, decimals: u32) -> Self {
        if self.scale <= decimals {
            return self.clone();
        }
        let unit = power_of_ten(self.scale - decimals);
        let half: BigInt = &unit / 2i32;
        let half = if self.mantissa.sign() == Sign::Minus { -half } else { half };
        Self { mantissa: (&self.mantissa + half) / unit, scale: decimals }
    }

    /// Only for drawing and for buckets.
    pub fn to_f64(&self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let scale = self.scale.max(other.scale);
        self.at_scale(scale).cmp(&other.at_scale(scale))
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Decimal {}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scale = self.scale as usize;
        let digits = format!("{:0>width$}", self.mantissa.magnitude().to_string(), width = scale + 1);
        let (whole, fraction) = digits.split_at(digits.len() - scale);
        let fraction = fraction.trim_end_matches('0');
        if self.mantissa.sign() == Sign::Minus {
            f.write_str("-")?;
        }
        f.write_str(whole)?;
        if fraction.is_empty() { Ok(()) } else { write!(f, ".{fraction}") }
    }
}

#[cfg(test)]
mod tests {
    use super::Decimal;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn nothing_is_lost_where_a_double_would_lose_it() {
        assert_eq!(
            d("9007199254740993").add(&d("0.0000000000000000001")).to_string(),
            "9007199254740993.0000000000000000001"
        );
        assert_eq!(d("0.1").add(&d("0.2")), d("0.3"));
        assert_eq!(d("-1.50").to_string(), "-1.5");
        assert_eq!(d("1.5e3").to_string(), "1500");
        assert_eq!(d("25E-3").to_string(), "0.025");
        assert!(d("9007199254740993") > d("9007199254740992"));
        assert_eq!(d("1").subtract(&d("1.05")).absolute(), d("0.05"));
    }

    #[test]
    fn an_average_is_rounded_and_not_cut() {
        assert_eq!(d("2").divided_by(3).to_string(), "0.666667");
        assert_eq!(d("-2").divided_by(3).to_string(), "-0.666667");
        assert_eq!(d("10").divided_by(4).to_string(), "2.5");
    }

    #[test]
    fn what_is_no_number_is_none() {
        for text in ["", "-", ".", "NaN", "Infinity", "1,5", "0x10", "1e999999999", "2026-01-01"] {
            assert!(Decimal::parse(text).is_none(), "{text}");
        }
    }
}
