use ratatui::style::{Color, Modifier, Style};
use vexo_protocol::{ConfirmMode, EffortLevel, ToolBadge};

pub use vexo_protocol::THEME_NAMES;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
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
    pub accent_alt: Color,
    pub key_fg: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub web_badge: Color,
    pub code_badge: Color,
    pub file_badge: Color,
    pub find_badge: Color,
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
}

struct ThemeSeed {
    name: &'static str,
    base: Color,
    border_dim: Color,
    text: Color,
    muted: Color,
    dim: Color,
    rail_dim: Color,
    accent: Color,
    accent_alt: Color,
    key_fg: Color,
    success: Color,
    warning: Color,
    error: Color,
    web_badge: Color,
    code_badge: Color,
    file_badge: Color,
    find_badge: Color,
}

const fn mix_u8(a: u8, b: u8, num: u32, den: u32) -> u8 {
    ((a as u32 * (den - num) + b as u32 * num) / den) as u8
}
const fn mix_rgb(a: Color, b: Color, num: u32, den: u32) -> Color {
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => Color::Rgb(
            mix_u8(ar, br, num, den),
            mix_u8(ag, bg, num, den),
            mix_u8(ab, bb, num, den),
        ),
        _ => a,
    }
}

impl Theme {
    pub fn dark() -> Self {
        Self::aurora()
    }

    const fn from_seed(s: ThemeSeed) -> Self {
        let hi = Color::Rgb(255, 255, 255);
        let bg_confirm_yes = mix_rgb(s.base, s.success, 270, 1000);
        let bg_confirm_guide = mix_rgb(s.base, s.accent, 250, 1000);
        let bg_confirm_cancel = mix_rgb(s.base, s.error, 270, 1000);
        Self {
            name: s.name,
            bg: Color::Reset,
            surface_panel: Color::Reset,
            surface_header: Color::Reset,
            surface_input: Color::Reset,
            surface_elevated: Color::Reset,
            surface_code: Color::Reset,
            border_dim: s.border_dim,
            text: s.text,
            muted: s.muted,
            dim: s.dim,
            rail_dim: s.rail_dim,
            accent: s.accent,
            accent_alt: s.accent_alt,
            key_fg: s.key_fg,
            success: s.success,
            warning: s.warning,
            error: s.error,
            web_badge: s.web_badge,
            code_badge: s.code_badge,
            file_badge: s.file_badge,
            find_badge: s.find_badge,
            pill_bg: mix_rgb(s.base, s.text, 75, 1000),
            keycap_bg: mix_rgb(s.base, s.text, 110, 1000),
            input_bg: s.base,
            focus_bg: mix_rgb(s.base, s.accent, 200, 1000),
            diff_add_bg: mix_rgb(s.base, s.success, 160, 1000),
            diff_del_bg: mix_rgb(s.base, s.error, 170, 1000),
            confirm_warn_bg: mix_rgb(s.base, s.warning, 160, 1000),
            confirm_yes_fg: mix_rgb(s.text, hi, 550, 1000),
            confirm_yes_bg: bg_confirm_yes,
            confirm_guide_fg: mix_rgb(s.text, hi, 550, 1000),
            confirm_guide_bg: bg_confirm_guide,
            confirm_cancel_fg: mix_rgb(s.text, hi, 550, 1000),
            confirm_cancel_bg: bg_confirm_cancel,
            popup_selected_bg: mix_rgb(s.base, s.accent_alt, 200, 1000),
        }
    }

    pub const fn aurora() -> Self {
        Self::from_seed(ThemeSeed {
            name: "aurora",
            base: Color::Rgb(19, 26, 38),
            border_dim: Color::Rgb(46, 62, 86),
            text: Color::Rgb(232, 239, 247),
            muted: Color::Rgb(166, 176, 187),
            dim: Color::Rgb(132, 142, 156),
            rail_dim: Color::Rgb(46, 62, 86),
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
        })
    }

    pub const fn nord() -> Self {
        Self::from_seed(ThemeSeed {
            name: "nord",
            base: Color::Rgb(46, 52, 64),
            border_dim: Color::Rgb(76, 86, 106),
            text: Color::Rgb(229, 233, 240),
            muted: Color::Rgb(193, 201, 212),
            dim: Color::Rgb(162, 170, 182),
            rail_dim: Color::Rgb(76, 86, 106),
            accent: Color::Rgb(162, 207, 219),
            accent_alt: Color::Rgb(183, 202, 220),
            key_fg: Color::Rgb(173, 206, 206),
            success: Color::Rgb(186, 206, 168),
            warning: Color::Rgb(235, 203, 139),
            error: Color::Rgb(222, 172, 175),
            web_badge: Color::Rgb(180, 198, 217),
            code_badge: Color::Rgb(225, 177, 162),
            file_badge: Color::Rgb(203, 177, 197),
            find_badge: Color::Rgb(152, 195, 194),
        })
    }

    pub const fn tokyo_night() -> Self {
        Self::from_seed(ThemeSeed {
            name: "tokyo-night",
            base: Color::Rgb(26, 27, 38),
            border_dim: Color::Rgb(59, 66, 97),
            text: Color::Rgb(192, 202, 245),
            muted: Color::Rgb(134, 171, 247),
            dim: Color::Rgb(132, 139, 169),
            rail_dim: Color::Rgb(59, 66, 97),
            accent: Color::Rgb(125, 207, 255),
            accent_alt: Color::Rgb(188, 155, 247),
            key_fg: Color::Rgb(135, 171, 248),
            success: Color::Rgb(158, 206, 106),
            warning: Color::Rgb(224, 175, 104),
            error: Color::Rgb(247, 118, 142),
            web_badge: Color::Rgb(125, 207, 255),
            code_badge: Color::Rgb(255, 158, 100),
            file_badge: Color::Rgb(187, 154, 247),
            find_badge: Color::Rgb(115, 218, 202),
        })
    }

    pub const fn catppuccin() -> Self {
        Self::from_seed(ThemeSeed {
            name: "catppuccin",
            base: Color::Rgb(30, 30, 46),
            border_dim: Color::Rgb(69, 71, 90),
            text: Color::Rgb(205, 214, 244),
            muted: Color::Rgb(170, 177, 202),
            dim: Color::Rgb(140, 144, 160),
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
        })
    }

    pub const fn gruvbox() -> Self {
        Self::from_seed(ThemeSeed {
            name: "gruvbox",
            base: Color::Rgb(40, 40, 40),
            border_dim: Color::Rgb(80, 73, 69),
            text: Color::Rgb(235, 219, 178),
            muted: Color::Rgb(191, 180, 164),
            dim: Color::Rgb(161, 152, 143),
            rail_dim: Color::Rgb(80, 73, 69),
            accent: Color::Rgb(166, 190, 182),
            accent_alt: Color::Rgb(250, 189, 47),
            key_fg: Color::Rgb(152, 197, 135),
            success: Color::Rgb(185, 188, 40),
            warning: Color::Rgb(250, 189, 47),
            error: Color::Rgb(252, 130, 115),
            web_badge: Color::Rgb(146, 185, 185),
            code_badge: Color::Rgb(254, 144, 54),
            file_badge: Color::Rgb(216, 147, 164),
            find_badge: Color::Rgb(142, 192, 124),
        })
    }

    pub const fn monochrome() -> Self {
        Self::from_seed(ThemeSeed {
            name: "monochrome",
            base: Color::Rgb(28, 28, 28),
            border_dim: Color::Rgb(64, 64, 64),
            text: Color::Rgb(236, 236, 236),
            muted: Color::Rgb(185, 185, 185),
            dim: Color::Rgb(143, 143, 143),
            rail_dim: Color::Rgb(64, 64, 64),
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
        })
    }

    pub const fn dracula() -> Self {
        Self::from_seed(ThemeSeed {
            name: "dracula",
            base: Color::Rgb(40, 42, 54),
            border_dim: Color::Rgb(68, 71, 90),
            text: Color::Rgb(248, 248, 242),
            muted: Color::Rgb(192, 193, 216),
            dim: Color::Rgb(147, 158, 193),
            rail_dim: Color::Rgb(68, 71, 90),
            accent: Color::Rgb(139, 233, 253),
            accent_alt: Color::Rgb(210, 182, 251),
            key_fg: Color::Rgb(255, 167, 217),
            success: Color::Rgb(80, 250, 123),
            warning: Color::Rgb(241, 250, 140),
            error: Color::Rgb(255, 133, 133),
            web_badge: Color::Rgb(139, 233, 253),
            code_badge: Color::Rgb(255, 184, 108),
            file_badge: Color::Rgb(190, 150, 249),
            find_badge: Color::Rgb(80, 250, 123),
        })
    }

    pub const fn one_dark() -> Self {
        Self::from_seed(ThemeSeed {
            name: "one-dark",
            base: Color::Rgb(40, 44, 52),
            border_dim: Color::Rgb(62, 68, 81),
            text: Color::Rgb(185, 191, 202),
            muted: Color::Rgb(184, 187, 193),
            dim: Color::Rgb(151, 156, 163),
            rail_dim: Color::Rgb(62, 68, 81),
            accent: Color::Rgb(131, 193, 242),
            accent_alt: Color::Rgb(218, 170, 233),
            key_fg: Color::Rgb(122, 199, 206),
            success: Color::Rgb(157, 199, 127),
            warning: Color::Rgb(229, 192, 123),
            error: Color::Rgb(232, 151, 156),
            web_badge: Color::Rgb(122, 189, 242),
            code_badge: Color::Rgb(215, 168, 123),
            file_badge: Color::Rgb(212, 151, 228),
            find_badge: Color::Rgb(99, 188, 199),
        })
    }

    pub const fn solarized_dark() -> Self {
        Self::from_seed(ThemeSeed {
            name: "solarized-dark",
            base: Color::Rgb(0, 43, 54),
            border_dim: Color::Rgb(7, 54, 66),
            text: Color::Rgb(175, 186, 187),
            muted: Color::Rgb(169, 180, 180),
            dim: Color::Rgb(137, 152, 157),
            rail_dim: Color::Rgb(7, 54, 66),
            accent: Color::Rgb(124, 185, 228),
            accent_alt: Color::Rgb(110, 192, 184),
            key_fg: Color::Rgb(110, 192, 184),
            success: Color::Rgb(172, 185, 80),
            warning: Color::Rgb(204, 173, 76),
            error: Color::Rgb(233, 131, 129),
            web_badge: Color::Rgb(116, 181, 226),
            code_badge: Color::Rgb(223, 145, 112),
            file_badge: Color::Rgb(151, 156, 213),
            find_badge: Color::Rgb(85, 181, 173),
        })
    }

    pub const fn kanagawa() -> Self {
        Self::from_seed(ThemeSeed {
            name: "kanagawa",
            base: Color::Rgb(31, 31, 40),
            border_dim: Color::Rgb(54, 54, 70),
            text: Color::Rgb(220, 215, 186),
            muted: Color::Rgb(200, 192, 147),
            dim: Color::Rgb(146, 145, 138),
            rail_dim: Color::Rgb(54, 54, 70),
            accent: Color::Rgb(143, 168, 221),
            accent_alt: Color::Rgb(178, 161, 203),
            key_fg: Color::Rgb(142, 175, 165),
            success: Color::Rgb(152, 187, 108),
            warning: Color::Rgb(230, 195, 132),
            error: Color::Rgb(238, 120, 113),
            web_badge: Color::Rgb(127, 180, 202),
            code_badge: Color::Rgb(255, 160, 102),
            file_badge: Color::Rgb(165, 147, 194),
            find_badge: Color::Rgb(122, 168, 159),
        })
    }

    pub const fn rose_pine() -> Self {
        Self::from_seed(ThemeSeed {
            name: "rose-pine",
            base: Color::Rgb(25, 23, 36),
            border_dim: Color::Rgb(64, 61, 82),
            text: Color::Rgb(224, 222, 244),
            muted: Color::Rgb(169, 166, 189),
            dim: Color::Rgb(139, 136, 158),
            rail_dim: Color::Rgb(64, 61, 82),
            accent: Color::Rgb(156, 207, 216),
            accent_alt: Color::Rgb(196, 167, 231),
            key_fg: Color::Rgb(235, 188, 186),
            success: Color::Rgb(120, 177, 199),
            warning: Color::Rgb(246, 193, 119),
            error: Color::Rgb(235, 111, 146),
            web_badge: Color::Rgb(156, 207, 216),
            code_badge: Color::Rgb(246, 193, 119),
            file_badge: Color::Rgb(196, 167, 231),
            find_badge: Color::Rgb(90, 160, 188),
        })
    }

    pub const fn everforest() -> Self {
        Self::from_seed(ThemeSeed {
            name: "everforest",
            base: Color::Rgb(45, 53, 59),
            border_dim: Color::Rgb(83, 91, 86),
            text: Color::Rgb(212, 200, 173),
            muted: Color::Rgb(195, 202, 197),
            dim: Color::Rgb(160, 168, 162),
            rail_dim: Color::Rgb(83, 91, 86),
            accent: Color::Rgb(187, 207, 156),
            accent_alt: Color::Rgb(166, 209, 203),
            key_fg: Color::Rgb(224, 197, 143),
            success: Color::Rgb(187, 207, 157),
            warning: Color::Rgb(223, 195, 139),
            error: Color::Rgb(237, 167, 169),
            web_badge: Color::Rgb(161, 205, 199),
            code_badge: Color::Rgb(222, 173, 197),
            file_badge: Color::Rgb(221, 171, 194),
            find_badge: Color::Rgb(146, 200, 159),
        })
    }

    pub const fn ayu_mirage() -> Self {
        Self::from_seed(ThemeSeed {
            name: "ayu-mirage",
            base: Color::Rgb(31, 36, 48),
            border_dim: Color::Rgb(59, 66, 80),
            text: Color::Rgb(204, 202, 194),
            muted: Color::Rgb(175, 181, 190),
            dim: Color::Rgb(141, 148, 158),
            rail_dim: Color::Rgb(59, 66, 80),
            accent: Color::Rgb(115, 208, 255),
            accent_alt: Color::Rgb(255, 204, 102),
            key_fg: Color::Rgb(255, 213, 128),
            success: Color::Rgb(186, 230, 126),
            warning: Color::Rgb(255, 213, 128),
            error: Color::Rgb(242, 135, 121),
            web_badge: Color::Rgb(115, 208, 255),
            code_badge: Color::Rgb(255, 204, 102),
            file_badge: Color::Rgb(212, 191, 255),
            find_badge: Color::Rgb(149, 230, 203),
        })
    }

    pub const fn monokai_pro() -> Self {
        Self::from_seed(ThemeSeed {
            name: "monokai-pro",
            base: Color::Rgb(45, 42, 46),
            border_dim: Color::Rgb(90, 85, 90),
            text: Color::Rgb(252, 252, 250),
            muted: Color::Rgb(195, 195, 195),
            dim: Color::Rgb(162, 160, 162),
            rail_dim: Color::Rgb(90, 85, 90),
            accent: Color::Rgb(255, 216, 102),
            accent_alt: Color::Rgb(255, 172, 192),
            key_fg: Color::Rgb(120, 220, 232),
            success: Color::Rgb(169, 220, 118),
            warning: Color::Rgb(255, 216, 102),
            error: Color::Rgb(255, 132, 161),
            web_badge: Color::Rgb(120, 220, 232),
            code_badge: Color::Rgb(252, 157, 110),
            file_badge: Color::Rgb(174, 160, 242),
            find_badge: Color::Rgb(120, 220, 232),
        })
    }

    pub const fn github_dark() -> Self {
        Self::from_seed(ThemeSeed {
            name: "github-dark",
            base: Color::Rgb(13, 17, 23),
            border_dim: Color::Rgb(48, 54, 61),
            text: Color::Rgb(201, 209, 217),
            muted: Color::Rgb(144, 153, 161),
            dim: Color::Rgb(124, 131, 141),
            rail_dim: Color::Rgb(48, 54, 61),
            accent: Color::Rgb(88, 166, 255),
            accent_alt: Color::Rgb(188, 140, 255),
            key_fg: Color::Rgb(121, 192, 255),
            success: Color::Rgb(63, 185, 80),
            warning: Color::Rgb(210, 153, 34),
            error: Color::Rgb(248, 81, 73),
            web_badge: Color::Rgb(88, 166, 255),
            code_badge: Color::Rgb(240, 136, 62),
            file_badge: Color::Rgb(188, 140, 255),
            find_badge: Color::Rgb(57, 197, 207),
        })
    }

    pub const fn synthwave_84() -> Self {
        Self::from_seed(ThemeSeed {
            name: "synthwave-84",
            base: Color::Rgb(38, 35, 53),
            border_dim: Color::Rgb(73, 66, 98),
            text: Color::Rgb(240, 239, 241),
            muted: Color::Rgb(183, 174, 208),
            dim: Color::Rgb(156, 148, 177),
            rail_dim: Color::Rgb(73, 66, 98),
            accent: Color::Rgb(255, 155, 227),
            accent_alt: Color::Rgb(54, 249, 246),
            key_fg: Color::Rgb(254, 222, 93),
            success: Color::Rgb(114, 241, 184),
            warning: Color::Rgb(254, 222, 93),
            error: Color::Rgb(254, 120, 129),
            web_badge: Color::Rgb(54, 249, 246),
            code_badge: Color::Rgb(255, 147, 70),
            file_badge: Color::Rgb(184, 149, 232),
            find_badge: Color::Rgb(114, 241, 184),
        })
    }

    pub fn by_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "aurora" => Self::aurora(),
            "nord" => Self::nord(),
            "tokyo-night" | "tokyonight" => Self::tokyo_night(),
            "catppuccin" | "catppuccin-mocha" => Self::catppuccin(),
            "gruvbox" => Self::gruvbox(),
            "monochrome" | "mono" => Self::monochrome(),
            "dracula" => Self::dracula(),
            "one-dark" | "onedark" => Self::one_dark(),
            "solarized-dark" => Self::solarized_dark(),
            "kanagawa" | "kanagawa-wave" => Self::kanagawa(),
            "rose-pine" | "rosepine" => Self::rose_pine(),
            "everforest" => Self::everforest(),
            "ayu-mirage" | "ayu" => Self::ayu_mirage(),
            "monokai-pro" => Self::monokai_pro(),
            "github-dark" | "github" => Self::github_dark(),
            "synthwave-84" | "synthwave" => Self::synthwave_84(),
            _ => Self::aurora(),
        }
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

    pub fn fx_palette(self) -> vexo_fx::FxPalette {
        use vexo_fx::Rgba;
        let mut pal = vexo_fx::FxPalette::dark();
        pal.accent = Rgba::from_color(self.accent);
        pal.success = Rgba::from_color(self.success);
        pal.warning = Rgba::from_color(self.warning);
        pal.error = Rgba::from_color(self.error);
        pal.web = Rgba::from_color(self.web_badge);
        pal.file = Rgba::from_color(self.file_badge);
        pal.find = Rgba::from_color(self.find_badge);
        pal.text = Rgba::from_color(self.text);
        pal.muted = Rgba::from_color(self.muted);
        pal.dim = Rgba::from_color(self.dim);
        pal.rail_dim = Rgba::from_color(self.rail_dim);
        pal
    }
}

/// Fixed Vex identity palette: themes restyle the UI, never the mascot.
pub fn mascot_palette() -> vexo_fx::FxPalette {
    vexo_fx::FxPalette::dark()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_themes_are_transparent_and_distinct() {
        assert!(THEME_NAMES.len() >= 16);
        let mut names = std::collections::BTreeSet::new();
        let mut accents = std::collections::BTreeSet::new();
        let mut backgrounds = std::collections::BTreeSet::new();
        for name in THEME_NAMES {
            let t = Theme::by_name(name);
            assert!(names.insert(t.name), "duplicate theme name {name}");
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
            assert_ne!(
                t.input_bg,
                Color::Reset,
                "theme {name} needs a composer well tint"
            );
            accents.insert(format!("{:?}", t.accent));
            backgrounds.insert(format!("{:?}", t.input_bg));
        }
        assert_eq!(
            accents.len(),
            THEME_NAMES.len(),
            "each theme needs a distinct accent"
        );
        assert!(
            backgrounds.len() >= 12,
            "themes should bring real base tints"
        );
        assert_eq!(Theme::by_name("unknown").name(), "aurora");
    }

    #[test]
    fn mascot_palette_is_constant_across_themes() {
        let fixed = super::mascot_palette();
        for name in THEME_NAMES {
            let theme = Theme::by_name(name);
            let ui = theme.fx_palette();
            assert_eq!(
                ui.shell_hi, fixed.shell_hi,
                "theme {name} changed mascot shell"
            );
            assert_eq!(ui.shell_mid, fixed.shell_mid);
            assert_eq!(ui.shell_lo, fixed.shell_lo);
            assert_eq!(ui.visor_bg, fixed.visor_bg, "theme {name} changed visor");
            assert_eq!(ui.coral, fixed.coral, "theme {name} changed mascot coral");
            assert_eq!(ui.cheek, fixed.cheek, "theme {name} changed mascot cheek");
        }
    }

    fn rel_lum(c: Color) -> f32 {
        let Color::Rgb(r, g, b) = c else { return 0.0 };
        let f = |v: u8| {
            let x = v as f32 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
    }
    fn cr(a: Color, b: Color) -> f32 {
        let (l1, l2) = (rel_lum(a), rel_lum(b));
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn functional_theme_roles_meet_contrast_targets() {
        let mut fails = Vec::new();
        for name in THEME_NAMES {
            let t = Theme::by_name(name);
            let mut assert_cr = |label: &str, a: Color, b: Color, min: f32| {
                let got = cr(a, b);
                if got < min {
                    fails.push(format!("{name} {label} {got:.2}<{min} ({a:?} on {b:?})"));
                }
            };
            assert_cr("text on base", t.text, t.input_bg, 4.5);
            assert_cr("muted on base", t.muted, t.input_bg, 4.5);
            assert_cr("muted on focus", t.muted, t.focus_bg, 4.4);
            assert_cr("dim on base", t.dim, t.input_bg, 3.8);
            assert_cr("error on base", t.error, t.input_bg, 4.5);
            assert_cr("error on diff_del", t.error, t.diff_del_bg, 4.3);
            assert_cr("success on diff_add", t.success, t.diff_add_bg, 4.3);
            assert_cr("warning on warn", t.warning, t.confirm_warn_bg, 4.3);
            assert_cr("accent on focus", t.accent, t.focus_bg, 4.5);
            assert_cr("accent on popup", t.accent, t.popup_selected_bg, 4.3);
            assert_cr("key on keycap", t.key_fg, t.keycap_bg, 4.5);
            assert_cr("muted on pill", t.muted, t.pill_bg, 4.5);
            assert_cr("confirm yes", t.confirm_yes_fg, t.confirm_yes_bg, 4.5);
            assert_cr("confirm guide", t.confirm_guide_fg, t.confirm_guide_bg, 4.5);
            assert_cr(
                "confirm cancel",
                t.confirm_cancel_fg,
                t.confirm_cancel_bg,
                4.5,
            );
            assert_cr("web badge", t.web_badge, t.focus_bg, 4.3);
            assert_cr("code badge", t.code_badge, t.confirm_warn_bg, 4.3);
            assert_cr("file badge", t.file_badge, t.diff_del_bg, 4.3);
            assert_cr("find badge", t.find_badge, t.diff_add_bg, 4.3);
        }
        assert!(fails.is_empty(), "contrast failures:\n{}", fails.join("\n"));
    }
}
