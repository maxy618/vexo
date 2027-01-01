use ratatui::style::{Color, Modifier, Style};
use vexo_core::config::MotionMode;
use vexo_protocol::{ConfirmMode, EffortLevel, ToolBadge};

pub const THEME_NAMES: &[&str] = &[
    "aurora",
    "nord",
    "tokyo-night",
    "catppuccin",
    "gruvbox",
    "monochrome",
];

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
    pub bg: Color,
    // Native transparent canvas: surfaces remain Color::Reset so vexo blends seamlessly into the user's terminal.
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
    pub accent_alt: Color,
    pub key_fg: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub web_badge: Color,
    pub code_badge: Color,
    pub file_badge: Color,
    pub find_badge: Color,
    pub mascot_body: Color,
    pub mascot_dim: Color,
    // Targeted interactive highlight backgrounds only (never full-canvas slabs).
    pub pill_bg: Color,
    pub keycap_bg: Color,
    pub input_bg: Color,
    pub focus_bg: Color,
    pub diff_add_bg: Color,
    pub diff_del_bg: Color,
    pub confirm_warn_bg: Color,
    pub confirm_yes_fg: Color,
    pub confirm_yes_bg: Color,
    pub confirm_guide_fg: Color,
    pub confirm_guide_bg: Color,
    pub confirm_cancel_fg: Color,
    pub confirm_cancel_bg: Color,
    pub popup_selected_bg: Color,
    pub motion: MotionMode,
}

impl Theme {
    pub fn dark() -> Self {
        Self::aurora()
    }

    pub const fn aurora() -> Self {
        Self {
            name: "aurora",
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: Color::Rgb(46, 62, 86),
            text: Color::Rgb(232, 239, 247),
            muted: Color::Rgb(140, 152, 168),
            dim: Color::Rgb(96, 110, 128),
            rail_dim: Color::Rgb(48, 66, 86),
            accent: Color::Rgb(78, 242, 255),
            accent_alt: Color::Rgb(108, 186, 255),
            key_fg: Color::Rgb(126, 224, 255),
            success: Color::Rgb(86, 240, 165),
            warning: Color::Rgb(255, 190, 59),
            error: Color::Rgb(255, 92, 108),
            web_badge: Color::Rgb(89, 178, 255),
            code_badge: Color::Rgb(255, 148, 92),
            file_badge: Color::Rgb(200, 140, 255),
            find_badge: Color::Rgb(66, 245, 179),
            mascot_body: Color::Rgb(244, 248, 255),
            mascot_dim: Color::Rgb(146, 166, 196),
            pill_bg: Color::Rgb(23, 31, 45),
            keycap_bg: Color::Rgb(28, 39, 56),
            input_bg: Color::Rgb(19, 26, 38),
            focus_bg: Color::Rgb(24, 44, 68),
            diff_add_bg: Color::Rgb(14, 44, 28),
            diff_del_bg: Color::Rgb(46, 18, 26),
            confirm_warn_bg: Color::Rgb(56, 38, 14),
            confirm_yes_fg: Color::Rgb(240, 255, 248),
            confirm_yes_bg: Color::Rgb(18, 92, 62),
            confirm_guide_fg: Color::Rgb(232, 252, 255),
            confirm_guide_bg: Color::Rgb(16, 78, 114),
            confirm_cancel_fg: Color::Rgb(255, 236, 240),
            confirm_cancel_bg: Color::Rgb(122, 32, 48),
            popup_selected_bg: Color::Rgb(22, 46, 72),
            motion: MotionMode::Full,
        }
    }

    pub const fn nord() -> Self {
        Self {
            name: "nord",
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: Color::Rgb(76, 86, 106),
            text: Color::Rgb(229, 233, 240),
            muted: Color::Rgb(145, 156, 178),
            dim: Color::Rgb(100, 112, 134),
            rail_dim: Color::Rgb(67, 76, 94),
            accent: Color::Rgb(136, 192, 208),
            accent_alt: Color::Rgb(129, 161, 193),
            key_fg: Color::Rgb(143, 188, 187),
            success: Color::Rgb(163, 190, 140),
            warning: Color::Rgb(235, 203, 139),
            error: Color::Rgb(191, 97, 106),
            web_badge: Color::Rgb(129, 161, 193),
            code_badge: Color::Rgb(208, 135, 112),
            file_badge: Color::Rgb(180, 142, 173),
            find_badge: Color::Rgb(143, 188, 187),
            mascot_body: Color::Rgb(236, 239, 244),
            mascot_dim: Color::Rgb(143, 156, 180),
            pill_bg: Color::Rgb(46, 54, 70),
            keycap_bg: Color::Rgb(52, 62, 82),
            input_bg: Color::Rgb(41, 48, 63),
            focus_bg: Color::Rgb(46, 56, 76),
            diff_add_bg: Color::Rgb(34, 54, 44),
            diff_del_bg: Color::Rgb(62, 34, 42),
            confirm_warn_bg: Color::Rgb(62, 52, 28),
            confirm_yes_fg: Color::Rgb(236, 244, 244),
            confirm_yes_bg: Color::Rgb(62, 92, 68),
            confirm_guide_fg: Color::Rgb(236, 244, 244),
            confirm_guide_bg: Color::Rgb(52, 78, 96),
            confirm_cancel_fg: Color::Rgb(255, 236, 239),
            confirm_cancel_bg: Color::Rgb(98, 46, 54),
            popup_selected_bg: Color::Rgb(52, 64, 88),
            motion: MotionMode::Full,
        }
    }

    pub const fn tokyo_night() -> Self {
        Self {
            name: "tokyo-night",
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: Color::Rgb(59, 66, 97),
            text: Color::Rgb(192, 202, 245),
            muted: Color::Rgb(122, 162, 247),
            dim: Color::Rgb(86, 95, 137),
            rail_dim: Color::Rgb(65, 72, 104),
            accent: Color::Rgb(125, 207, 255),
            accent_alt: Color::Rgb(187, 154, 247),
            key_fg: Color::Rgb(122, 162, 247),
            success: Color::Rgb(158, 206, 106),
            warning: Color::Rgb(224, 175, 104),
            error: Color::Rgb(247, 118, 142),
            web_badge: Color::Rgb(125, 207, 255),
            code_badge: Color::Rgb(255, 158, 100),
            file_badge: Color::Rgb(187, 154, 247),
            find_badge: Color::Rgb(115, 218, 202),
            mascot_body: Color::Rgb(232, 236, 255),
            mascot_dim: Color::Rgb(145, 156, 200),
            pill_bg: Color::Rgb(33, 39, 58),
            keycap_bg: Color::Rgb(40, 48, 72),
            input_bg: Color::Rgb(28, 33, 49),
            focus_bg: Color::Rgb(41, 46, 66),
            diff_add_bg: Color::Rgb(28, 46, 34),
            diff_del_bg: Color::Rgb(54, 26, 38),
            confirm_warn_bg: Color::Rgb(58, 44, 22),
            confirm_yes_fg: Color::Rgb(240, 250, 240),
            confirm_yes_bg: Color::Rgb(46, 92, 58),
            confirm_guide_fg: Color::Rgb(235, 246, 255),
            confirm_guide_bg: Color::Rgb(38, 74, 112),
            confirm_cancel_fg: Color::Rgb(255, 235, 242),
            confirm_cancel_bg: Color::Rgb(110, 36, 54),
            popup_selected_bg: Color::Rgb(48, 56, 86),
            motion: MotionMode::Full,
        }
    }

    pub const fn catppuccin() -> Self {
        Self {
            name: "catppuccin",
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: Color::Rgb(69, 71, 90),
            text: Color::Rgb(205, 214, 244),
            muted: Color::Rgb(166, 173, 200),
            dim: Color::Rgb(108, 112, 134),
            rail_dim: Color::Rgb(69, 71, 90),
            accent: Color::Rgb(137, 220, 235),
            accent_alt: Color::Rgb(137, 180, 250),
            key_fg: Color::Rgb(180, 190, 254),
            success: Color::Rgb(166, 227, 161),
            warning: Color::Rgb(249, 226, 175),
            error: Color::Rgb(243, 139, 168),
            web_badge: Color::Rgb(137, 180, 250),
            code_badge: Color::Rgb(250, 179, 135),
            file_badge: Color::Rgb(203, 166, 247),
            find_badge: Color::Rgb(148, 226, 213),
            mascot_body: Color::Rgb(244, 246, 255),
            mascot_dim: Color::Rgb(160, 166, 196),
            pill_bg: Color::Rgb(42, 44, 62),
            keycap_bg: Color::Rgb(49, 51, 72),
            input_bg: Color::Rgb(36, 38, 54),
            focus_bg: Color::Rgb(49, 50, 68),
            diff_add_bg: Color::Rgb(34, 52, 42),
            diff_del_bg: Color::Rgb(58, 32, 46),
            confirm_warn_bg: Color::Rgb(62, 50, 34),
            confirm_yes_fg: Color::Rgb(240, 252, 242),
            confirm_yes_bg: Color::Rgb(44, 88, 68),
            confirm_guide_fg: Color::Rgb(238, 244, 255),
            confirm_guide_bg: Color::Rgb(46, 70, 108),
            confirm_cancel_fg: Color::Rgb(255, 238, 244),
            confirm_cancel_bg: Color::Rgb(110, 44, 64),
            popup_selected_bg: Color::Rgb(58, 60, 82),
            motion: MotionMode::Full,
        }
    }

    pub const fn gruvbox() -> Self {
        Self {
            name: "gruvbox",
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: Color::Rgb(80, 73, 69),
            text: Color::Rgb(235, 219, 178),
            muted: Color::Rgb(168, 153, 132),
            dim: Color::Rgb(124, 111, 100),
            rail_dim: Color::Rgb(80, 73, 69),
            accent: Color::Rgb(131, 165, 152),
            accent_alt: Color::Rgb(250, 189, 47),
            key_fg: Color::Rgb(142, 192, 124),
            success: Color::Rgb(184, 187, 38),
            warning: Color::Rgb(250, 189, 47),
            error: Color::Rgb(251, 73, 52),
            web_badge: Color::Rgb(69, 133, 136),
            code_badge: Color::Rgb(254, 128, 25),
            file_badge: Color::Rgb(211, 134, 155),
            find_badge: Color::Rgb(142, 192, 124),
            mascot_body: Color::Rgb(251, 241, 199),
            mascot_dim: Color::Rgb(168, 153, 132),
            pill_bg: Color::Rgb(54, 49, 46),
            keycap_bg: Color::Rgb(62, 57, 53),
            input_bg: Color::Rgb(48, 44, 41),
            focus_bg: Color::Rgb(60, 56, 54),
            diff_add_bg: Color::Rgb(44, 56, 34),
            diff_del_bg: Color::Rgb(64, 32, 28),
            confirm_warn_bg: Color::Rgb(64, 48, 22),
            confirm_yes_fg: Color::Rgb(251, 241, 199),
            confirm_yes_bg: Color::Rgb(60, 86, 42),
            confirm_guide_fg: Color::Rgb(251, 241, 199),
            confirm_guide_bg: Color::Rgb(52, 78, 80),
            confirm_cancel_fg: Color::Rgb(255, 238, 228),
            confirm_cancel_bg: Color::Rgb(116, 42, 34),
            popup_selected_bg: Color::Rgb(60, 56, 54),
            motion: MotionMode::Full,
        }
    }

    pub const fn monochrome() -> Self {
        Self {
            name: "monochrome",
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: Color::Rgb(64, 64, 64),
            text: Color::Rgb(236, 236, 236),
            muted: Color::Rgb(156, 156, 156),
            dim: Color::Rgb(108, 108, 108),
            rail_dim: Color::Rgb(70, 70, 70),
            accent: Color::Rgb(242, 242, 242),
            accent_alt: Color::Rgb(196, 196, 196),
            key_fg: Color::Rgb(255, 255, 255),
            success: Color::Rgb(212, 212, 212),
            warning: Color::Rgb(232, 232, 232),
            error: Color::Rgb(255, 255, 255),
            web_badge: Color::Rgb(200, 200, 200),
            code_badge: Color::Rgb(184, 184, 184),
            file_badge: Color::Rgb(218, 218, 218),
            find_badge: Color::Rgb(196, 196, 196),
            mascot_body: Color::Rgb(250, 250, 250),
            mascot_dim: Color::Rgb(148, 148, 148),
            pill_bg: Color::Rgb(38, 38, 38),
            keycap_bg: Color::Rgb(48, 48, 48),
            input_bg: Color::Rgb(32, 32, 32),
            focus_bg: Color::Rgb(46, 46, 46),
            diff_add_bg: Color::Rgb(40, 40, 40),
            diff_del_bg: Color::Rgb(56, 56, 56),
            confirm_warn_bg: Color::Rgb(52, 52, 52),
            confirm_yes_fg: Color::Rgb(255, 255, 255),
            confirm_yes_bg: Color::Rgb(72, 72, 72),
            confirm_guide_fg: Color::Rgb(245, 245, 245),
            confirm_guide_bg: Color::Rgb(58, 58, 58),
            confirm_cancel_fg: Color::Rgb(255, 255, 255),
            confirm_cancel_bg: Color::Rgb(88, 88, 88),
            popup_selected_bg: Color::Rgb(52, 52, 52),
            motion: MotionMode::Full,
        }
    }

    pub fn by_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "nord" => Self::nord(),
            "tokyo-night" | "tokyonight" => Self::tokyo_night(),
            "catppuccin" => Self::catppuccin(),
            "gruvbox" => Self::gruvbox(),
            "monochrome" | "mono" => Self::monochrome(),
            _ => Self::aurora(),
        }
    }

    pub const fn with_motion(mut self, motion: MotionMode) -> Self {
        self.motion = motion;
        self
    }

    /// Effective animation clock for UI effects. `Calm` runs at reduced
    /// speed and `Off` freezes all motion at time zero.
    pub fn clock(self, time: f32) -> f32 {
        time * self.motion.speed()
    }

    pub fn name(self) -> &'static str {
        self.name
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
            "systemd-ops" => (self.warning, self.confirm_warn_bg),
            "net-debug" | "screen" | "window" => (self.web_badge, self.focus_bg),
            "linux-rescue" | "sec-audit" => (self.find_badge, self.diff_add_bg),
            "data" => (self.accent, self.popup_selected_bg),
            "media" => (self.file_badge, self.diff_del_bg),
            _ => (self.key_fg, self.focus_bg),
        };
        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
    }

    pub fn header_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.bg)
    }

    pub fn border_style(self) -> Style {
        Style::default().fg(self.border_dim).bg(self.bg)
    }

    pub fn panel_text_style(self) -> Style {
        Style::default().fg(self.text).bg(self.bg)
    }

    pub fn panel_muted_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.bg)
    }

    pub fn panel_dim_style(self) -> Style {
        Style::default()
            .fg(self.dim)
            .bg(self.bg)
            .add_modifier(Modifier::ITALIC)
    }

    pub fn input_well_style(self) -> Style {
        Style::default().fg(self.text).bg(self.bg)
    }

    pub fn code_well_style(self) -> Style {
        Style::default().fg(self.text).bg(self.bg)
    }

    pub fn badge_pill_style(self, tool: ToolBadge) -> Style {
        let (fg, bg) = match tool {
            ToolBadge::Web | ToolBadge::Gui => (self.web_badge, self.focus_bg),
            ToolBadge::Code => (self.code_badge, self.confirm_warn_bg),
            ToolBadge::File | ToolBadge::Skill => (self.file_badge, self.diff_del_bg),
            ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs => {
                (self.find_badge, self.diff_add_bg)
            }
            ToolBadge::Todo => (self.success, self.diff_add_bg),
            ToolBadge::Bash | ToolBadge::Finish => (self.accent, self.popup_selected_bg),
        };
        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
    }

    pub fn popup_selected_style(self) -> Style {
        Style::default()
            .fg(self.text)
            .bg(self.popup_selected_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn popup_row_style(self) -> Style {
        Style::default().fg(self.text).bg(self.bg)
    }

    pub fn popup_meta_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.bg)
    }

    pub fn focus_row_style(self) -> Style {
        Style::default()
            .fg(self.text)
            .bg(self.focus_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn confirm_button_style(self, focused: bool, kind: u8) -> Style {
        if focused {
            let (fg, bg) = match kind {
                0 => (self.confirm_yes_fg, self.confirm_yes_bg),
                1 => (self.confirm_guide_fg, self.confirm_guide_bg),
                _ => (self.confirm_cancel_fg, self.confirm_cancel_bg),
            };
            Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.muted).bg(self.pill_bg)
        }
    }

    pub fn model_chip_style(self) -> Style {
        Style::default().fg(self.muted).bg(self.pill_bg)
    }

    pub fn keycap_style(self) -> Style {
        Style::default()
            .fg(self.key_fg)
            .bg(self.keycap_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn mode_pill_style(self, mode: ConfirmMode) -> Style {
        let (fg, bg) = match mode {
            ConfirmMode::Auto => (self.accent, self.focus_bg),
            ConfirmMode::All => (self.warning, self.confirm_warn_bg),
            ConfirmMode::None => (self.success, self.diff_add_bg),
        };
        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
    }

    pub fn effort_pill_style(self, effort: EffortLevel) -> Style {
        let (fg, bg, bold) = match effort {
            EffortLevel::Off | EffortLevel::Low => (self.muted, self.pill_bg, false),
            EffortLevel::Medium => (self.key_fg, self.pill_bg, true),
            EffortLevel::High => (self.accent, self.focus_bg, true),
            EffortLevel::XHigh => (self.warning, self.confirm_warn_bg, true),
        };
        let st = Style::default().fg(fg).bg(bg);
        if bold {
            st.add_modifier(Modifier::BOLD)
        } else {
            st
        }
    }

    pub fn value_pill_style(self, accent: bool) -> Style {
        let fg = if accent { self.key_fg } else { self.text };
        Style::default().fg(fg).bg(self.pill_bg)
    }

    pub fn input_strip_style(self) -> Style {
        Style::default().fg(self.text).bg(self.input_bg)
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
        let body = Rgba::from_color(self.mascot_body);
        let dim = Rgba::from_color(self.mascot_dim);
        vexo_fx::FxPalette {
            accent: Rgba::from_color(self.accent),
            success: Rgba::from_color(self.success),
            warning: Rgba::from_color(self.warning),
            error: Rgba::from_color(self.error),
            web: Rgba::from_color(self.web_badge),
            file: Rgba::from_color(self.file_badge),
            find: Rgba::from_color(self.find_badge),
            coral: if self.name == "monochrome" {
                Rgba::from_color(self.muted)
            } else {
                Rgba::from_rgb(255, 110, 84)
            },
            cheek: if self.name == "monochrome" {
                Rgba::from_color(self.dim)
            } else {
                Rgba::from_rgb(255, 107, 139)
            },
            text: Rgba::from_color(self.text),
            muted: Rgba::from_color(self.muted),
            dim: Rgba::from_color(self.dim),
            rail_dim: Rgba::from_color(self.rail_dim),
            shell_hi: body,
            shell_mid: body.lerp(dim, 0.22),
            shell_lo: dim,
            shell_rim: Rgba::from_color(self.border_dim),
            shell_spec: Rgba::WHITE,
            visor_bg: if self.name == "monochrome" {
                Rgba::from_rgb(8, 8, 8)
            } else {
                Rgba::from_rgb(7, 10, 17)
            },
            visor_rim: Rgba::from_color(self.muted),
            visor_gloss: Rgba::from_color(self.accent).with_alpha(0.22),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_themes_are_transparent_and_distinct() {
        assert_eq!(THEME_NAMES.len(), 6);
        let mut accents = std::collections::BTreeSet::new();
        for name in THEME_NAMES {
            let t = Theme::by_name(name);
            assert_eq!(
                t.bg,
                Color::Reset,
                "theme {name} must use transparent canvas"
            );
            assert_eq!(t.surface_panel, Color::Reset);
            assert_eq!(t.surface_input, Color::Reset);
            assert_eq!(t.surface_header, Color::Reset);
            assert_eq!(t.surface_elevated, Color::Reset);
            assert_eq!(t.surface_code, Color::Reset);
            accents.insert(format!("{:?}", t.accent));
        }
        assert_eq!(accents.len(), 6, "each theme should have a distinct accent");
        assert_eq!(Theme::by_name("unknown").name(), "aurora");
    }

    #[test]
    fn with_motion_preserves_palette() {
        let full = Theme::by_name("nord");
        let calm = full.with_motion(vexo_core::config::MotionMode::Off);
        assert_eq!(full.motion, vexo_core::config::MotionMode::Full);
        assert_eq!(calm.motion, vexo_core::config::MotionMode::Off);
        assert_eq!(calm.name(), full.name());
        assert_eq!(calm.accent, full.accent);
        assert_eq!(calm.input_bg, full.input_bg);
        assert_eq!(calm.clock(4.0), 0.0);
        let calm = full.with_motion(vexo_core::config::MotionMode::Calm);
        assert!(calm.clock(4.0) < 4.0);
        assert!(calm.clock(4.0) > 0.0);
    }
}
