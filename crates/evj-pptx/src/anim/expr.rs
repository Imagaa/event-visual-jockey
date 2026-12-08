//! PowerPoint animation value formulas ("1+#ppt_h/2", "#ppt_y+.1", "sin(6*pi*$)") — a small
//! recursive-descent evaluator. Unknown names read as 0; errors give None.

/// Longest formula evaluated (bytes); PowerPoint's own formulas are a few dozen characters.
pub const MAX_FORMULA: usize = 1024;

pub struct Vars {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// `$`: time progress 0..1.
    pub t: f64,
}

struct P<'s> {
    s: &'s [u8],
    i: usize,
    v: &'s Vars,
    depth: u32,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let mut a = self.term()?;
        loop {
            if self.eat(b'+') {
                a += self.term()?;
            } else if self.eat(b'-') {
                a -= self.term()?;
            } else {
                break;
            }
        }
        self.depth -= 1;
        Some(a)
    }
    fn term(&mut self) -> Option<f64> {
        let mut a = self.power()?;
        loop {
            if self.eat(b'*') {
                a *= self.power()?;
            } else if self.eat(b'/') {
                let b = self.power()?;
                a = if b == 0.0 { 0.0 } else { a / b };
            } else if self.eat(b'%') {
                let b = self.power()?;
                a = if b == 0.0 { 0.0 } else { a % b };
            } else {
                break;
            }
        }
        Some(a)
    }
    fn power(&mut self) -> Option<f64> {
        let a = self.unary()?;
        if self.eat(b'^') {
            let b = self.unary()?;
            return Some(a.powf(b));
        }
        Some(a)
    }
    /// Leading signs are counted in a loop (no recursion), so long sign chains are safe.
    fn unary(&mut self) -> Option<f64> {
        let mut negative = false;
        loop {
            if self.eat(b'-') {
                negative = !negative;
            } else if !self.eat(b'+') {
                break;
            }
        }
        let a = self.atom()?;
        Some(if negative { -a } else { a })
    }
    fn atom(&mut self) -> Option<f64> {
        let c = self.peek()?;
        if c == b'(' {
            self.i += 1;
            let v = self.expr()?;
            self.eat(b')');
            return Some(v);
        }
        if c.is_ascii_digit() || c == b'.' {
            let st = self.i;
            while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                self.i += 1;
            }
            if self.i < self.s.len() && (self.s[self.i] == b'e' || self.s[self.i] == b'E') && self.s.get(self.i + 1).is_some_and(|d| d.is_ascii_digit() || *d == b'-' || *d == b'+') {
                self.i += 2;
                while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    self.i += 1;
                }
            }
            return std::str::from_utf8(&self.s[st..self.i]).ok()?.parse().ok();
        }
        if c == b'$' {
            self.i += 1;
            return Some(self.v.t);
        }
        if c == b'#' || c.is_ascii_alphabetic() || c == b'_' {
            let st = self.i;
            self.i += 1;
            while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_') {
                self.i += 1;
            }
            let name = std::str::from_utf8(&self.s[st..self.i]).ok()?.to_ascii_lowercase();
            if self.peek() == Some(b'(') {
                self.i += 1;
                let mut args = Vec::new();
                if !self.eat(b')') {
                    loop {
                        args.push(self.expr()?);
                        if self.eat(b',') {
                            continue;
                        }
                        self.eat(b')');
                        break;
                    }
                }
                let a = |k: usize| args.get(k).copied().unwrap_or(0.0);
                return Some(match name.as_str() {
                    "abs" => a(0).abs(),
                    "sin" => a(0).sin(),
                    "cos" => a(0).cos(),
                    "tan" => a(0).tan(),
                    "asin" => a(0).clamp(-1.0, 1.0).asin(),
                    "acos" => a(0).clamp(-1.0, 1.0).acos(),
                    "atan" => a(0).atan(),
                    "sqrt" => a(0).max(0.0).sqrt(),
                    "ln" => {
                        if a(0) > 0.0 {
                            a(0).ln()
                        } else {
                            0.0
                        }
                    }
                    "exp" => a(0).exp(),
                    "min" => a(0).min(a(1)),
                    "max" => a(0).max(a(1)),
                    "ceil" => a(0).ceil(),
                    "floor" => a(0).floor(),
                    // Deterministic stand-in for rand(x).
                    "rand" => a(0) * 0.5,
                    _ => 0.0,
                });
            }
            return Some(match name.as_str() {
                "#ppt_x" => self.v.x,
                "#ppt_y" => self.v.y,
                "#ppt_w" => self.v.w,
                "#ppt_h" => self.v.h,
                "pi" => std::f64::consts::PI,
                "e" => std::f64::consts::E,
                _ => 0.0,
            });
        }
        None
    }
}

pub fn eval(s: &str, v: &Vars) -> Option<f64> {
    if s.len() > MAX_FORMULA {
        return None;
    }
    let mut p = P { s: s.as_bytes(), i: 0, v, depth: 0 };
    let r = p.expr()?;
    p.ws();
    (p.i == p.s.len() && r.is_finite()).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v() -> Vars {
        Vars { x: 0.25, y: 0.5, w: 0.2, h: 0.1, t: 0.5 }
    }

    #[test]
    fn powerpoint_formulas() {
        assert_eq!(eval("#ppt_x", &v()), Some(0.25));
        assert_eq!(eval("1+#ppt_h/2", &v()), Some(1.05));
        assert_eq!(eval("0-#ppt_w/2", &v()), Some(-0.1));
        assert_eq!(eval("#ppt_y+.1", &v()), Some(0.6));
        assert!((eval("sin(pi*$)", &v()).unwrap() - 1.0).abs() < 1e-12);
        assert_eq!(eval("2*(3+4)", &v()), Some(14.0));
        assert_eq!(eval("-#ppt_w", &v()), Some(-0.2));
        assert_eq!(eval("1/0", &v()), Some(0.0));
    }

    #[test]
    fn garbage_is_none_not_a_panic() {
        for s in ["", "(", "1+", "#", "foo(", "1 2", "((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((1"] {
            let _ = eval(s, &v());
        }
        assert_eq!(eval("1 2", &v()), None);
    }

    #[test]
    fn long_sign_chains_do_not_overflow_the_stack() {
        let minus = format!("{}1", "-".repeat(400_000));
        let _ = eval(&minus, &v());
        let mixed = format!("{}1", "+-".repeat(200_000));
        let _ = eval(&mixed, &v());
        // Short sign chains still work.
        assert_eq!(eval("--1", &v()), Some(1.0));
        assert_eq!(eval("-+-2", &v()), Some(2.0));
        assert_eq!(eval("2^-1", &v()), Some(0.5));
    }

    #[test]
    fn oversized_formulas_are_rejected() {
        let long = format!("1{}", "+1".repeat(MAX_FORMULA));
        assert_eq!(eval(&long, &v()), None);
    }
}
