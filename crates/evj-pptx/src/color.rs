//! DrawingML colours: srgb / scheme / system / preset / hsl / scRGB values and their
//! transforms (lumMod, tint, shade, alpha, …) applied in document order.
use crate::xml::{self, N};
use std::collections::HashMap;

/// Straight-alpha sRGB, components 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    pub const TRANSPARENT: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

    pub fn rgb8(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
    }

    pub fn from_hex(s: &str) -> Option<Rgba> {
        let s = s.trim().trim_start_matches('#');
        if s.len() != 6 || !s.is_ascii() {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        Some(Rgba::rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    pub fn to_hex(self) -> String {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("{:02X}{:02X}{:02X}", c(self.r), c(self.g), c(self.b))
    }

    pub fn with_alpha(self, a: f32) -> Rgba {
        Rgba { a: a.clamp(0.0, 1.0), ..self }
    }

    pub fn skia(self) -> resvg::tiny_skia::Color {
        resvg::tiny_skia::Color::from_rgba(self.r.clamp(0.0, 1.0), self.g.clamp(0.0, 1.0), self.b.clamp(0.0, 1.0), self.a.clamp(0.0, 1.0)).unwrap_or(resvg::tiny_skia::Color::BLACK)
    }
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// (h 0..360, s 0..1, l 0..1)
pub fn rgb_to_hsl(c: Rgba) -> (f32, f32, f32) {
    let (r, g, b) = (c.r, c.g, c.b);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32, a: f32) -> Rgba {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    if s <= 0.0 {
        return Rgba { r: l, g: l, b: l, a };
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let h = h.rem_euclid(360.0) / 360.0;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Rgba { r: f(h + 1.0 / 3.0), g: f(h), b: f(h - 1.0 / 3.0), a }
}

/// What scheme colour names resolve against.
#[derive(Debug, Clone, Default)]
pub struct ColorCtx {
    /// Theme colours: dk1, lt1, dk2, lt2, accent1..6, hlink, folHlink.
    pub scheme: HashMap<String, Rgba>,
    /// Master colour map (bg1 → lt1, tx1 → dk1, …), possibly overridden by slide/layout.
    pub map: HashMap<String, String>,
    /// `phClr` substitute (style matrix references).
    pub ph: Option<Rgba>,
}

impl ColorCtx {
    pub fn scheme_color(&self, name: &str) -> Option<Rgba> {
        if name == "phClr" {
            return Some(self.ph.unwrap_or(Rgba::BLACK));
        }
        let mapped = self.map.get(name).map(String::as_str).unwrap_or(match name {
            "bg1" => "lt1",
            "tx1" => "dk1",
            "bg2" => "lt2",
            "tx2" => "dk2",
            other => other,
        });
        self.scheme.get(mapped).or_else(|| self.scheme.get(name)).copied()
    }

    pub fn with_ph(&self, ph: Option<Rgba>) -> ColorCtx {
        ColorCtx { ph, ..self.clone() }
    }
}

const COLOR_ELEMENTS: &[&str] = &["srgbClr", "schemeClr", "sysClr", "prstClr", "hslClr", "scrgbClr"];

/// The colour element inside `n` (e.g. the child of `solidFill`).
pub fn find_color(n: N) -> Option<N> {
    xml::kids(n).into_iter().find(|c| COLOR_ELEMENTS.contains(&xml::name(*c)))
}

/// Parses a colour element (srgbClr, schemeClr, …) with its transforms.
pub fn parse_color(n: N, ctx: &ColorCtx) -> Option<Rgba> {
    let base = match xml::name(n) {
        "srgbClr" => Rgba::from_hex(xml::attr(n, "val")?)?,
        "schemeClr" => ctx.scheme_color(xml::attr(n, "val")?)?,
        "sysClr" => xml::attr(n, "lastClr").and_then(Rgba::from_hex).unwrap_or(match xml::attr(n, "val").unwrap_or("") {
            "window" | "highlightText" | "btnHighlight" | "menu" | "infoBk" => Rgba::WHITE,
            "btnFace" | "3dLight" | "menuBar" => Rgba::rgb8(0xF0, 0xF0, 0xF0),
            "highlight" | "hotLight" => Rgba::rgb8(0x00, 0x78, 0xD7),
            "grayText" | "btnShadow" => Rgba::rgb8(0x6D, 0x6D, 0x6D),
            _ => Rgba::BLACK,
        }),
        "prstClr" => preset_color(xml::attr(n, "val")?).unwrap_or(Rgba::BLACK),
        "hslClr" => {
            let h = xml::f64a(n, "hue").unwrap_or(0.0) / 60000.0;
            let s = xml::pcta(n, "sat").unwrap_or(0.0);
            let l = xml::pcta(n, "lum").unwrap_or(0.0);
            hsl_to_rgb(h as f32, s as f32, l as f32, 1.0)
        }
        "scrgbClr" => {
            let c = |k| to_srgb(xml::pcta(n, k).unwrap_or(0.0) as f32);
            Rgba { r: c("r"), g: c("g"), b: c("b"), a: 1.0 }
        }
        _ => return None,
    };
    Some(apply_transforms(base, n))
}

/// The colour inside a fill-ish element (`solidFill`, `buClr`, …).
pub fn color_in(n: N, ctx: &ColorCtx) -> Option<Rgba> {
    parse_color(find_color(n)?, ctx)
}

fn apply_transforms(mut c: Rgba, n: N) -> Rgba {
    for t in n.children().filter(|c| c.is_element()) {
        let v = xml::pcta(t, "val").unwrap_or(0.0) as f32;
        match xml::name(t) {
            "alpha" => c.a = v.clamp(0.0, 1.0),
            "alphaMod" => c.a = (c.a * v).clamp(0.0, 1.0),
            "alphaOff" => c.a = (c.a + v).clamp(0.0, 1.0),
            "lumMod" | "lumOff" | "lum" | "satMod" | "satOff" | "sat" => {
                let (h, mut s, mut l) = rgb_to_hsl(c);
                match xml::name(t) {
                    "lumMod" => l *= v,
                    "lumOff" => l += v,
                    "lum" => l = v,
                    "satMod" => s *= v,
                    "satOff" => s += v,
                    _ => s = v,
                }
                c = hsl_to_rgb(h, s, l, c.a);
            }
            "hueMod" | "hueOff" | "hue" => {
                let (mut h, s, l) = rgb_to_hsl(c);
                let deg = xml::f64a(t, "val").unwrap_or(0.0) as f32 / 60000.0;
                match xml::name(t) {
                    "hueMod" => h *= v,
                    "hueOff" => h += deg,
                    _ => h = deg,
                }
                c = hsl_to_rgb(h, s, l, c.a);
            }
            "tint" => {
                // In linear light, as Office does: 4472C4 tint 40% → CFD5EA.
                let f = |x: f32| to_srgb(1.0 - (1.0 - to_linear(x)) * v);
                c = Rgba { r: f(c.r), g: f(c.g), b: f(c.b), a: c.a };
            }
            "shade" => {
                let f = |x: f32| to_srgb(to_linear(x) * v);
                c = Rgba { r: f(c.r), g: f(c.g), b: f(c.b), a: c.a };
            }
            "comp" => {
                let (h, s, l) = rgb_to_hsl(c);
                c = hsl_to_rgb(h + 180.0, s, l, c.a);
            }
            "inv" => c = Rgba { r: 1.0 - c.r, g: 1.0 - c.g, b: 1.0 - c.b, a: c.a },
            "gray" => {
                let y = 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
                c = Rgba { r: y, g: y, b: y, a: c.a };
            }
            "gamma" => c = Rgba { r: to_srgb(c.r), g: to_srgb(c.g), b: to_srgb(c.b), a: c.a },
            "invGamma" => c = Rgba { r: to_linear(c.r), g: to_linear(c.g), b: to_linear(c.b), a: c.a },
            "red" | "redMod" | "redOff" | "green" | "greenMod" | "greenOff" | "blue" | "blueMod" | "blueOff" => {
                let nm = xml::name(t);
                let ch = if nm.starts_with("red") {
                    &mut c.r
                } else if nm.starts_with("green") {
                    &mut c.g
                } else {
                    &mut c.b
                };
                let lin = to_linear(*ch);
                let out = if nm.ends_with("Mod") {
                    lin * v
                } else if nm.ends_with("Off") {
                    lin + v
                } else {
                    v
                };
                *ch = to_srgb(out);
            }
            _ => {}
        }
    }
    Rgba { r: c.r.clamp(0.0, 1.0), g: c.g.clamp(0.0, 1.0), b: c.b.clamp(0.0, 1.0), a: c.a.clamp(0.0, 1.0) }
}

pub fn preset_color(name: &str) -> Option<Rgba> {
    let hex = match name {
        "black" => "000000",
        "white" => "FFFFFF",
        "red" => "FF0000",
        "green" => "008000",
        "lime" => "00FF00",
        "blue" => "0000FF",
        "yellow" => "FFFF00",
        "cyan" | "aqua" => "00FFFF",
        "magenta" | "fuchsia" => "FF00FF",
        "gray" | "grey" => "808080",
        "silver" => "C0C0C0",
        "maroon" => "800000",
        "navy" => "000080",
        "olive" => "808000",
        "purple" => "800080",
        "teal" => "008080",
        "orange" => "FFA500",
        "pink" => "FFC0CB",
        "brown" => "A52A2A",
        "gold" => "FFD700",
        "darkBlue" | "dkBlue" => "00008B",
        "darkRed" | "dkRed" => "8B0000",
        "darkGreen" | "dkGreen" => "006400",
        "darkGray" | "dkGray" | "darkGrey" | "dkGrey" => "A9A9A9",
        "lightGray" | "ltGray" | "lightGrey" | "ltGrey" => "D3D3D3",
        "lightBlue" | "ltBlue" => "ADD8E6",
        "lightGreen" | "ltGreen" => "90EE90",
        "lightYellow" | "ltYellow" => "FFFFE0",
        "violet" => "EE82EE",
        "indigo" => "4B0082",
        "coral" => "FF7F50",
        "salmon" => "FA8072",
        "tomato" => "FF6347",
        "khaki" => "F0E68C",
        "beige" => "F5F5DC",
        "ivory" => "FFFFF0",
        "crimson" => "DC143C",
        "turquoise" => "40E0D0",
        "tan" => "D2B48C",
        "orchid" => "DA70D6",
        "plum" => "DDA0DD",
        "skyBlue" => "87CEEB",
        "steelBlue" => "4682B4",
        "royalBlue" => "4169E1",
        "slateGray" | "slateGrey" => "708090",
        "dimGray" | "dimGrey" => "696969",
        "wheat" => "F5DEB3",
        "chocolate" => "D2691E",
        "firebrick" => "B22222",
        "forestGreen" => "228B22",
        "seaGreen" => "2E8B57",
        "darkOrange" | "dkOrange" => "FF8C00",
        "darkViolet" | "dkViolet" => "9400D3",
        "lavender" => "E6E6FA",
        "mintCream" => "F5FFFA",
        "snow" => "FFFAFA",
        "whiteSmoke" => "F5F5F5",
        "gainsboro" => "DCDCDC",
        _ => return None,
    };
    Rgba::from_hex(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> ColorCtx {
        let mut c = ColorCtx::default();
        c.scheme.insert("accent1".into(), Rgba::from_hex("4472C4").unwrap());
        c.scheme.insert("lt1".into(), Rgba::WHITE);
        c.scheme.insert("dk1".into(), Rgba::BLACK);
        c
    }

    fn col(x: &str) -> Rgba {
        let d = roxmltree::Document::parse(x).unwrap();
        parse_color(d.root_element(), &ctx()).unwrap()
    }

    #[test]
    fn tint_matches_office_table_band() {
        assert_eq!(col(r#"<schemeClr val="accent1"><tint val="40000"/></schemeClr>"#).to_hex(), "CFD5EA");
        assert_eq!(col(r#"<schemeClr val="accent1"><tint val="20000"/></schemeClr>"#).to_hex(), "E9EBF5");
    }

    #[test]
    fn lum_mod_off_like_theme_variants() {
        // accent1 "lighter 40%" = lumMod 60000 lumOff 40000 → 8FAADC in Office.
        assert_eq!(col(r#"<schemeClr val="accent1"><lumMod val="60000"/><lumOff val="40000"/></schemeClr>"#).to_hex(), "8FAADC");
        // "darker 25%" = lumMod 75000 → 2F5597.
        assert_eq!(col(r#"<schemeClr val="accent1"><lumMod val="75000"/></schemeClr>"#).to_hex(), "2F5597");
    }

    #[test]
    fn scheme_mapping_and_alpha() {
        let c = col(r#"<schemeClr val="bg1"><alpha val="50000"/></schemeClr>"#);
        assert_eq!(c.to_hex(), "FFFFFF");
        assert!((c.a - 0.5).abs() < 1e-6);
        assert_eq!(col(r#"<srgbClr val="FF0000"><shade val="50000"/></srgbClr>"#).to_hex(), "BC0000");
        assert_eq!(col(r#"<sysClr val="windowText" lastClr="000000"/>"#).to_hex(), "000000");
        assert_eq!(col(r#"<prstClr val="red"/>"#).to_hex(), "FF0000");
    }
}
