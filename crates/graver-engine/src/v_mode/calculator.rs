//! Exact rational arithmetic; round only the final decimal presentation.

const MAX_NESTING: u8 = 32;

pub(super) fn evaluate(input: &str) -> Option<String> {
    let mut parser = Parser(input.as_bytes());
    let result = parser.expression(0, 0)?;
    parser.0.is_empty().then(|| result.decimal())
}

struct Parser<'a>(&'a [u8]);

impl Parser<'_> {
    fn consume(&mut self, byte: u8) -> bool {
        if let Some(rest) = self.0.strip_prefix(&[byte]) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn expression(&mut self, precedence: u8, nesting: u8) -> Option<Fraction> {
        let negative = self.consume(b'-');
        let mut left = if self.consume(b'(') {
            if nesting >= MAX_NESTING {
                return None;
            }
            let value = self.expression(0, nesting + 1)?;
            if !self.consume(b')') {
                return None;
            }
            value
        } else {
            self.literal()?
        };
        if negative {
            left.num = left.num.checked_neg()?;
        }

        // A recursive call either consumes '(' or strictly increases precedence.
        while let Some((&op, rest)) = self.0.split_first() {
            let priority = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if priority <= precedence {
                break;
            }
            self.0 = rest;
            let right = self.expression(priority, nesting)?;
            left = left.apply(op, right)?;
        }
        Some(left)
    }

    fn literal(&mut self) -> Option<Fraction> {
        let (mut num, mut den) = (0_i128, 1_i128);
        let mut decimal = false;
        let mut has_digit = false;
        while let Some((&ch, rest)) = self.0.split_first() {
            if ch.is_ascii_digit() {
                num = num.checked_mul(10)?.checked_add(i128::from(ch - b'0'))?;
                if decimal {
                    den = den.checked_mul(10)?;
                }
                has_digit = true;
            } else if ch == b'.' && !decimal && has_digit {
                decimal = true;
                has_digit = false;
            } else {
                break;
            }
            self.0 = rest;
        }
        if !has_digit {
            return None;
        }
        Fraction::new(num, den)
    }
}

struct Fraction {
    num: i64,
    den: i64,
}

impl Fraction {
    fn new(num: i128, den: i128) -> Option<Self> {
        if den == 0 {
            return None;
        }
        let (mut a, mut b) = (num.checked_abs()?, den.checked_abs()?);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let divisor = if den < 0 { -a } else { a };
        Some(Self {
            num: (num / divisor).try_into().ok()?,
            den: (den / divisor).try_into().ok()?,
        })
    }

    // The positive i64 denominators bound even both cross products together
    // to i128. Reject a result that no longer fits after reduction.
    fn apply(self, op: u8, rhs: Self) -> Option<Self> {
        let (a, b) = (i128::from(self.num), i128::from(self.den));
        let (c, d) = (i128::from(rhs.num), i128::from(rhs.den));
        match op {
            b'+' => Self::new(a * d + b * c, b * d),
            b'-' => Self::new(a * d - b * c, b * d),
            b'*' => Self::new(a * c, b * d),
            b'/' => Self::new(a * d, b * c),
            _ => None,
        }
    }

    fn decimal(self) -> String {
        if self.den == 1 {
            return self.num.to_string();
        }
        // 19 places represent even 1 / i64::MAX without rounding to zero.
        const SCALE: i128 = 10_i128.pow(19);
        let sign = if self.num < 0 { "-" } else { "" };
        let den = i128::from(self.den);
        let value = (i128::from(self.num).abs() * SCALE + den / 2) / den;
        let mut output = format!("{sign}{}.{:019}", value / SCALE, value % SCALE);
        output.truncate(output.trim_end_matches('0').len());
        output
    }
}
