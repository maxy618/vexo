use ratatui::style::{Color, Modifier, Style};
use vexo_protocol::ToolBadge;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub text: Color,
    pub muted: Color,
    pub dim: Color,
    pub rail_dim: Color,
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub web_badge: Color,
    pub file_badge: Color,
    pub find_badge: Color,
    pub mascot_body: Color,
    pub mascot_dim: Color,
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            bg: Color::Reset,
            text: Color::Rgb(230, 237, 243),
            muted: Color::Rgb(139, 148, 158),
            dim: Color::Rgb(96, 106, 119),
            rail_dim: Color::Rgb(54, 72, 86),
            accent: Color::Rgb(86, 212, 221),
            success: Color::Rgb(86, 211, 146),
            warning: Color::Rgb(238, 186, 88),
            error: Color::Rgb(242, 114, 114),
            web_badge: Color::Rgb(110, 188, 255),
            file_badge: Color::Rgb(186, 152, 255),
            find_badge: Color::Rgb(92, 224, 198),
            mascot_body: Color::Rgb(168, 206, 224),
            mascot_dim: Color::Rgb(96, 112, 128),
        }
    }

    pub fn text_style(self) -> Style {
        Style::default().fg(self.text).bg(self.bg)
    }

    pub fn muted_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.bg)
    }

    pub fn dim_style(self) -> Style {
        Style::default()
            .fg(self.dim)
            .bg(self.bg)
            .add_modifier(Modifier::ITALIC)
    }

    pub fn accent_style(self) -> Style {
        Style::default()
            .fg(self.accent)
            .bg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn success_style(self) -> Style {
        Style::default().fg(self.success).bg(self.bg)
    }

    pub fn warning_style(self) -> Style {
        Style::default()
            .fg(self.warning)
            .bg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn error_style(self) -> Style {
        Style::default().fg(self.error).bg(self.bg)
    }

    pub fn rail_style(self, active: bool) -> Style {
        if active {
            self.accent_style()
        } else {
            Style::default().fg(self.rail_dim).bg(self.bg)
        }
    }

    pub fn badge_style(self, tool: ToolBadge) -> Style {
        let fg = match tool {
            ToolBadge::Web => self.web_badge,
            ToolBadge::File => self.file_badge,
            ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs => self.find_badge,
            ToolBadge::Todo => self.success,
            ToolBadge::Bash | ToolBadge::Finish => self.accent,
        };
        Style::default()
            .fg(fg)
            .bg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn mascot_body_style(self) -> Style {
        Style::default()
            .fg(self.mascot_body)
            .bg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn mascot_dim_style(self) -> Style {
        Style::default().fg(self.mascot_dim).bg(self.bg)
    }

    pub fn fx_palette(self) -> vexo_fx::FxPalette {
        use vexo_fx::Rgba;
        vexo_fx::FxPalette {
            accent: Rgba::from_color(self.accent),
            success: Rgba::from_color(self.success),
            warning: Rgba::from_color(self.warning),
            error: Rgba::from_color(self.error),
            web: Rgba::from_color(self.web_badge),
            file: Rgba::from_color(self.file_badge),
            find: Rgba::from_color(self.find_badge),
            text: Rgba::from_color(self.text),
            muted: Rgba::from_color(self.muted),
            dim: Rgba::from_color(self.dim),
            rail_dim: Rgba::from_color(self.rail_dim),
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
}
