use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    pub fn from_color(c: Color) -> Self {
        match c {
            Color::Rgb(r, g, b) => Self::from_rgb(r, g, b),
            _ => Self::from_rgb(139, 148, 158),
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self {
            r: self.r,
            g: self.g,
            b: self.b,
            a,
        }
    }

    pub fn scale_rgb(self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 2.0);
        Self {
            r: (self.r * f).clamp(0.0, 1.0),
            g: (self.g * f).clamp(0.0, 1.0),
            b: (self.b * f).clamp(0.0, 1.0),
            a: self.a,
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * k,
            g: self.g + (other.g - self.g) * k,
            b: self.b + (other.b - self.b) * k,
            a: self.a + (other.a - self.a) * k,
        }
    }

    pub fn to_color(self) -> Color {
        Color::Rgb(
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    pub fn rgb_distance(self, other: Self) -> i32 {
        let dr = ((self.r - other.r).abs() * 255.0).round() as i32;
        let dg = ((self.g - other.g).abs() * 255.0).round() as i32;
        let db = ((self.b - other.b).abs() * 255.0).round() as i32;
        dr + dg + db
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxPalette {
    pub accent: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
    pub error: Rgba,
    pub web: Rgba,
    pub file: Rgba,
    pub find: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub dim: Rgba,
    pub rail_dim: Rgba,
    pub shell_hi: Rgba,
    pub shell_mid: Rgba,
    pub shell_lo: Rgba,
    pub shell_rim: Rgba,
    pub shell_spec: Rgba,
    pub visor_bg: Rgba,
    pub visor_rim: Rgba,
    pub visor_gloss: Rgba,
}

impl FxPalette {
    pub const fn dark() -> Self {
        Self {
            accent: Rgba::from_rgb(86, 212, 221),
            success: Rgba::from_rgb(86, 211, 146),
            warning: Rgba::from_rgb(238, 186, 88),
            error: Rgba::from_rgb(242, 114, 114),
            web: Rgba::from_rgb(110, 188, 255),
            file: Rgba::from_rgb(186, 152, 255),
            find: Rgba::from_rgb(92, 224, 198),
            text: Rgba::from_rgb(230, 237, 243),
            muted: Rgba::from_rgb(139, 148, 158),
            dim: Rgba::from_rgb(96, 106, 119),
            rail_dim: Rgba::from_rgb(54, 72, 86),
            shell_hi: Rgba::from_rgb(224, 244, 255),
            shell_mid: Rgba::from_rgb(154, 200, 226),
            shell_lo: Rgba::from_rgb(62, 95, 124),
            shell_rim: Rgba::from_rgb(34, 52, 70),
            shell_spec: Rgba::from_rgb(246, 252, 255),
            visor_bg: Rgba::from_rgb(9, 15, 26),
            visor_rim: Rgba::from_rgb(48, 70, 96),
            visor_gloss: Rgba::from_rgb(140, 195, 230),
        }
    }

    pub const fn sleep_shell_mid() -> Rgba {
        Rgba::from_rgb(86, 102, 118)
    }

    pub const fn sleep_shell_lo() -> Rgba {
        Rgba::from_rgb(46, 58, 72)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_compositing_and_rgb_distance_work() {
        let dst = Rgba::from_rgb(0, 0, 0);
        let src = Rgba::WHITE.with_alpha(0.5);
        let blended = dst.lerp(src, src.a);
        assert!((blended.r - 0.5).abs() < 0.01);
        assert_eq!(
            Rgba::from_rgb(10, 20, 30).rgb_distance(Rgba::from_rgb(12, 20, 30)),
            2
        );
        assert!(matches!(
            Rgba::from_rgb(86, 212, 221).to_color(),
            Color::Rgb(86, 212, 221)
        ));
    }
}
