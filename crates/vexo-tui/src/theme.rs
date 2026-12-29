use ratatui::style::{Color, Modifier, Style};
use vexo_protocol::ToolBadge;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub surface_panel: Color,
    pub surface_header: Color,
    pub surface_input: Color,
    pub surface_elevated: Color,
    pub surface_code: Color,
    pub border_dim: Color,
    pub text: Color,
    pub muted: Color,
    pub dim: Color,
    pub rail_dim: Color,
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub web_badge: Color,
    pub code_badge: Color,
    pub file_badge: Color,
    pub find_badge: Color,
    pub mascot_body: Color,
    pub mascot_dim: Color,
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            bg: Color::Reset,
            surface_panel: Color::Rgb(15, 20, 29),
            surface_header: Color::Rgb(20, 27, 40),
            surface_input: Color::Rgb(22, 31, 46),
            surface_elevated: Color::Rgb(25, 36, 53),
            surface_code: Color::Rgb(10, 14, 22),
            border_dim: Color::Rgb(42, 56, 78),
            text: Color::Rgb(230, 237, 243),
            muted: Color::Rgb(139, 148, 158),
            dim: Color::Rgb(96, 106, 119),
            rail_dim: Color::Rgb(54, 72, 86),
            accent: Color::Rgb(78, 242, 255),
            success: Color::Rgb(86, 240, 165),
            warning: Color::Rgb(255, 190, 59),
            error: Color::Rgb(255, 92, 108),
            web_badge: Color::Rgb(89, 178, 255),
            code_badge: Color::Rgb(255, 148, 92),
            file_badge: Color::Rgb(200, 140, 255),
            find_badge: Color::Rgb(66, 245, 179),
            mascot_body: Color::Rgb(244, 248, 255),
            mascot_dim: Color::Rgb(146, 166, 196),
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
            ToolBadge::Web | ToolBadge::Gui => self.web_badge,
            ToolBadge::Code => self.code_badge,
            ToolBadge::File | ToolBadge::Skill => self.file_badge,
            ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs => self.find_badge,
            ToolBadge::Todo => self.success,
            ToolBadge::Bash | ToolBadge::Finish => self.accent,
        };
        Style::default()
            .fg(fg)
            .bg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn mention_pill_style(self, mention: &str) -> Style {
        let clean = mention.trim().trim_start_matches('@').to_ascii_lowercase();
        let (fg, bg) = match clean.as_str() {
            "pptx" => (Color::Rgb(255, 214, 138), Color::Rgb(72, 46, 18)),
            "docx" => (Color::Rgb(168, 208, 255), Color::Rgb(20, 42, 78)),
            "pdf" => (Color::Rgb(255, 172, 184), Color::Rgb(78, 22, 34)),
            "media" => (Color::Rgb(236, 184, 255), Color::Rgb(54, 24, 74)),
            "systemd-ops" | "linux-rescue" | "sec-audit" => {
                (Color::Rgb(142, 246, 202), Color::Rgb(16, 60, 48))
            }
            "net-debug" | "screen" | "window" => {
                (Color::Rgb(126, 234, 252), Color::Rgb(16, 52, 72))
            }
            "data" => (Color::Rgb(142, 245, 228), Color::Rgb(16, 58, 60)),
            _ => (Color::Rgb(198, 184, 255), Color::Rgb(36, 32, 76)),
        };
        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
    }

    pub fn header_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.surface_header)
    }

    pub fn border_style(self) -> Style {
        Style::default().fg(self.border_dim).bg(self.surface_panel)
    }

    pub fn panel_text_style(self) -> Style {
        Style::default().fg(self.text).bg(self.surface_panel)
    }

    pub fn panel_muted_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.surface_panel)
    }

    pub fn panel_dim_style(self) -> Style {
        Style::default()
            .fg(self.dim)
            .bg(self.surface_panel)
            .add_modifier(Modifier::ITALIC)
    }

    pub fn input_well_style(self) -> Style {
        Style::default().fg(self.text).bg(self.surface_input)
    }

    pub fn code_well_style(self) -> Style {
        Style::default().fg(self.text).bg(self.surface_code)
    }

    pub fn badge_pill_style(self, tool: ToolBadge) -> Style {
        let (fg, bg) = match tool {
            ToolBadge::Web | ToolBadge::Gui => (self.web_badge, Color::Rgb(16, 38, 64)),
            ToolBadge::Code => (self.code_badge, Color::Rgb(58, 31, 20)),
            ToolBadge::File | ToolBadge::Skill => (self.file_badge, Color::Rgb(42, 26, 60)),
            ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs => {
                (self.find_badge, Color::Rgb(14, 46, 38))
            }
            ToolBadge::Todo => (self.success, Color::Rgb(14, 44, 34)),
            ToolBadge::Bash | ToolBadge::Finish => (self.accent, Color::Rgb(14, 42, 54)),
        };
        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
    }

    pub fn popup_selected_style(self) -> Style {
        Style::default()
            .fg(self.text)
            .bg(Color::Rgb(26, 44, 68))
            .add_modifier(Modifier::BOLD)
    }

    pub fn popup_row_style(self) -> Style {
        Style::default().fg(self.text).bg(self.surface_elevated)
    }

    pub fn popup_meta_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.surface_elevated)
    }

    pub fn confirm_button_style(self, focused: bool, kind: u8) -> Style {
        if focused {
            let (fg, bg) = match kind {
                0 => (Color::Rgb(240, 255, 248), Color::Rgb(18, 92, 62)),
                1 => (Color::Rgb(232, 252, 255), Color::Rgb(16, 78, 114)),
                _ => (Color::Rgb(255, 236, 240), Color::Rgb(122, 32, 48)),
            };
            Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.muted).bg(Color::Rgb(28, 40, 58))
        }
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
            coral: Rgba::from_rgb(255, 110, 84),
            cheek: Rgba::from_rgb(255, 107, 139),
            text: Rgba::from_color(self.text),
            muted: Rgba::from_color(self.muted),
            dim: Rgba::from_color(self.dim),
            rail_dim: Rgba::from_color(self.rail_dim),
            shell_hi: Rgba::from_rgb(244, 248, 255),
            shell_mid: Rgba::from_rgb(218, 229, 245),
            shell_lo: Rgba::from_rgb(146, 166, 196),
            shell_rim: Rgba::from_rgb(28, 38, 56),
            shell_spec: Rgba::from_rgb(255, 255, 255),
            visor_bg: Rgba::from_rgb(6, 9, 16),
            visor_rim: Rgba::from_rgb(104, 125, 156),
            visor_gloss: Rgba::from_rgb(27, 40, 64),
        }
    }
}
