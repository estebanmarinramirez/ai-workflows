use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// Crisp semantic color tokens derived from any active `ThemePalette`
/// (inspired by Helix / Bottom / GitUI / Tokyo Night).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub bg_surface: Color,
    pub bg_elevated: Color,
    pub selection_bg: Color,
    pub border_muted: Color,
    pub border_focus: Color,
    pub accent_primary: Color,
    pub accent_agy: Color,
    pub accent_claude: Color,
    pub accent_codex: Color,
    pub accent_grok: Color,
    pub status_ok: Color,
    pub status_warn: Color,
    pub status_live: Color,
    pub status_err: Color,
    pub text_primary: Color,
    pub text_muted: Color,
}

impl Theme {
    pub fn surface_style(&self) -> Style {
        Style::default().bg(self.bg_surface).fg(self.text_primary)
    }

    pub fn elevated_style(&self) -> Style {
        Style::default().bg(self.bg_elevated).fg(self.text_primary)
    }

    pub fn border_muted_style(&self) -> Style {
        Style::default().fg(self.border_muted).bg(self.bg_surface)
    }

    pub fn border_focus_style(&self) -> Style {
        Style::default()
            .fg(self.border_focus)
            .bg(self.bg_surface)
            .add_modifier(Modifier::BOLD)
    }

    pub fn modal_border_style(&self) -> Style {
        Style::default()
            .fg(self.border_focus)
            .bg(self.bg_elevated)
            .add_modifier(Modifier::BOLD)
    }

    pub fn selected_style(&self) -> Style {
        Style::default()
            .bg(self.selection_bg)
            .fg(self.text_primary)
            .add_modifier(Modifier::BOLD)
    }

    pub fn primary_accent_style(&self) -> Style {
        Style::default()
            .fg(self.accent_primary)
            .add_modifier(Modifier::BOLD)
    }

    pub fn muted_style(&self) -> Style {
        Style::default().fg(self.text_muted)
    }

    pub fn ok_style(&self) -> Style {
        Style::default()
            .fg(self.status_ok)
            .add_modifier(Modifier::BOLD)
    }

    pub fn warn_style(&self) -> Style {
        Style::default()
            .fg(self.status_warn)
            .add_modifier(Modifier::BOLD)
    }

    pub fn live_style(&self) -> Style {
        Style::default()
            .fg(self.status_live)
            .add_modifier(Modifier::BOLD)
    }

    pub fn err_style(&self) -> Style {
        Style::default()
            .fg(self.status_err)
            .add_modifier(Modifier::BOLD)
    }

    pub fn key_cap_style(&self) -> Style {
        Style::default()
            .bg(self.selection_bg)
            .fg(self.accent_primary)
            .add_modifier(Modifier::BOLD)
    }

    pub fn tab_active_style(&self) -> Style {
        Style::default()
            .bg(self.accent_primary)
            .fg(self.bg_surface)
            .add_modifier(Modifier::BOLD)
    }

    pub fn provider_color(&self, provider: &str) -> Color {
        let lower = provider.to_ascii_lowercase();
        if lower.starts_with("agy") || lower.contains("antigravity") {
            self.accent_agy
        } else if lower.starts_with("claude") {
            self.accent_claude
        } else if lower.starts_with("codex") {
            self.accent_codex
        } else if lower.starts_with("grok") {
            self.accent_grok
        } else {
            self.accent_primary
        }
    }

    pub fn provider_style(&self, provider: &str) -> Style {
        Style::default()
            .fg(self.provider_color(provider))
            .add_modifier(Modifier::BOLD)
    }

    pub fn provider_badge_style(&self, provider: &str) -> Style {
        let c = self.provider_color(provider);
        Style::default()
            .fg(c)
            .bg(self.bg_elevated)
            .add_modifier(Modifier::BOLD)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub name: &'static str,
    pub mode: ThemeMode,
    pub bg_hex: &'static str,
    pub fg_hex: &'static str,
    pub accent_hex: &'static str,
    pub selection_hex: &'static str,
    pub border_hex: &'static str,
    pub cursor_hex: &'static str,
    pub bg: Color,
    pub fg: Color,
    pub accent: Color,
    pub selection: Color,
    pub border: Color,
    pub cursor: Color,
}

impl ThemePalette {
    pub const fn effective_border(&self) -> Color {
        if colors_equal(self.border, self.bg) {
            self.selection
        } else {
            self.border
        }
    }

    pub const fn semantic(&self) -> Theme {
        let bg_elevated = blend_rgb(self.selection, self.bg, 45);
        let border_muted = blend_rgb(self.effective_border(), self.fg, 80);
        let text_muted = match self.mode {
            ThemeMode::Dark => blend_rgb(self.fg, self.bg, 58),
            ThemeMode::Light => blend_rgb(self.fg, self.bg, 62),
        };
        let (accent_agy, accent_claude, accent_codex, accent_grok) = match self.mode {
            ThemeMode::Dark => (
                Color::Rgb(56, 189, 248),  // cyan/sky blue
                Color::Rgb(251, 146, 60),  // amber/peach
                Color::Rgb(52, 211, 153),  // emerald
                Color::Rgb(192, 132, 252), // violet
            ),
            ThemeMode::Light => (
                Color::Rgb(2, 132, 199),
                Color::Rgb(194, 65, 12),
                Color::Rgb(5, 150, 105),
                Color::Rgb(126, 34, 206),
            ),
        };
        let (status_ok, status_warn, status_live, status_err) = match self.mode {
            ThemeMode::Dark => (
                Color::Rgb(115, 218, 202),
                Color::Rgb(224, 175, 104),
                Color::Rgb(158, 206, 106),
                Color::Rgb(247, 118, 142),
            ),
            ThemeMode::Light => (
                Color::Rgb(15, 118, 110),
                Color::Rgb(180, 83, 9),
                Color::Rgb(21, 128, 61),
                Color::Rgb(190, 18, 60),
            ),
        };

        Theme {
            bg_surface: self.bg,
            bg_elevated,
            selection_bg: self.selection,
            border_muted,
            border_focus: self.accent,
            accent_primary: self.accent,
            accent_agy,
            accent_claude,
            accent_codex,
            accent_grok,
            status_ok,
            status_warn,
            status_live,
            status_err,
            text_primary: self.fg,
            text_muted,
        }
    }

    pub fn base_style(&self) -> Style {
        Style::default().bg(self.bg).fg(self.fg)
    }

    pub fn header_style(&self) -> Style {
        Style::default()
            .bg(self.accent)
            .fg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn status_bar_style(&self) -> Style {
        Style::default().bg(self.selection).fg(self.fg)
    }

    pub fn active_border_style(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .bg(self.bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn inactive_border_style(&self) -> Style {
        Style::default().fg(self.effective_border()).bg(self.bg)
    }

    pub fn selected_row_style(&self) -> Style {
        Style::default()
            .bg(self.selection)
            .fg(self.fg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn accent_style(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    pub fn muted_style(&self) -> Style {
        self.semantic().muted_style()
    }

    pub fn ok_style(&self) -> Style {
        self.semantic().ok_style()
    }

    pub fn warn_style(&self) -> Style {
        self.semantic().warn_style()
    }

    pub fn err_style(&self) -> Style {
        self.semantic().err_style()
    }
}

const fn colors_equal(a: Color, b: Color) -> bool {
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => r1 == r2 && g1 == g2 && b1 == b2,
        _ => false,
    }
}

const fn blend_rgb(fg: Color, bg: Color, fg_weight_pct: u16) -> Color {
    match (fg, bg) {
        (Color::Rgb(fr, fg_c, fb), Color::Rgb(br, bg_c, bb)) => {
            let bg_w = 100 - fg_weight_pct;
            let r = ((fr as u16 * fg_weight_pct + br as u16 * bg_w) / 100) as u8;
            let g = ((fg_c as u16 * fg_weight_pct + bg_c as u16 * bg_w) / 100) as u8;
            let b = ((fb as u16 * fg_weight_pct + bb as u16 * bg_w) / 100) as u8;
            Color::Rgb(r, g, b)
        }
        _ => fg,
    }
}

const fn hex_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => panic!("invalid hex digit in static theme palette"),
    }
}

pub const fn parse_hex_color(hex: &'static str) -> Color {
    let bytes = hex.as_bytes();
    assert!(bytes.len() == 7 && bytes[0] == b'#', "expected #RRGGBB");
    let r = (hex_nibble(bytes[1]) << 4) | hex_nibble(bytes[2]);
    let g = (hex_nibble(bytes[3]) << 4) | hex_nibble(bytes[4]);
    let b = (hex_nibble(bytes[5]) << 4) | hex_nibble(bytes[6]);
    Color::Rgb(r, g, b)
}

#[allow(clippy::too_many_arguments)]
const fn define_theme(
    name: &'static str,
    mode: ThemeMode,
    bg_hex: &'static str,
    fg_hex: &'static str,
    accent_hex: &'static str,
    selection_hex: &'static str,
    border_hex: &'static str,
    cursor_hex: &'static str,
) -> ThemePalette {
    ThemePalette {
        name,
        mode,
        bg_hex,
        fg_hex,
        accent_hex,
        selection_hex,
        border_hex,
        cursor_hex,
        bg: parse_hex_color(bg_hex),
        fg: parse_hex_color(fg_hex),
        accent: parse_hex_color(accent_hex),
        selection: parse_hex_color(selection_hex),
        border: parse_hex_color(border_hex),
        cursor: parse_hex_color(cursor_hex),
    }
}

/// Canonical 23 stock themes from `compat/portable/panel-theme`.
pub const THEMES: &[ThemePalette] = &[
    define_theme(
        "catppuccin",
        ThemeMode::Dark,
        "#1e1e2e",
        "#cdd6f4",
        "#89b4fa",
        "#45475a",
        "#313244",
        "#cdd6f4",
    ),
    define_theme(
        "catppuccin-latte",
        ThemeMode::Light,
        "#eff1f5",
        "#4c4f69",
        "#1e66f5",
        "#ccd0da",
        "#dce0e8",
        "#4c4f69",
    ),
    define_theme(
        "ethereal",
        ThemeMode::Dark,
        "#060B1E",
        "#ffcead",
        "#7d82d9",
        "#252e56",
        "#131a3a",
        "#ffcead",
    ),
    define_theme(
        "everforest",
        ThemeMode::Dark,
        "#2d353b",
        "#d3c6aa",
        "#7fbbb3",
        "#3d484d",
        "#343f44",
        "#d3c6aa",
    ),
    define_theme(
        "flexoki-light",
        ThemeMode::Light,
        "#FFFCF0",
        "#100F0F",
        "#205EA6",
        "#CECDC3",
        "#E6E4D9",
        "#100F0F",
    ),
    define_theme(
        "gruvbox",
        ThemeMode::Dark,
        "#282828",
        "#d4be98",
        "#7daea3",
        "#504945",
        "#3c3836",
        "#d4be98",
    ),
    define_theme(
        "hackerman",
        ThemeMode::Dark,
        "#0B0C16",
        "#ddf7ff",
        "#82FB9C",
        "#1f253a",
        "#151828",
        "#ddf7ff",
    ),
    define_theme(
        "jade-horse",
        ThemeMode::Dark,
        "#142620",
        "#dfede5",
        "#8bcbb1",
        "#2b5147",
        "#203b31",
        "#f0faf4",
    ),
    define_theme(
        "kanagawa",
        ThemeMode::Dark,
        "#1f1f28",
        "#dcd7ba",
        "#dcd7ba",
        "#363646",
        "#223249",
        "#dcd7ba",
    ),
    define_theme(
        "last-horizon",
        ThemeMode::Dark,
        "#0c0b0c",
        "#FAFCFB",
        "#b59790",
        "#584e51",
        "#0c0b0c",
        "#e2dddc",
    ),
    define_theme(
        "lumon",
        ThemeMode::Dark,
        "#16242d",
        "#d6e2ee",
        "#8bc9eb",
        "#243d56",
        "#1b2d40",
        "#f2fcff",
    ),
    define_theme(
        "lupine",
        ThemeMode::Light,
        "#fafafa",
        "#212121",
        "#3264eb",
        "#d0d0d0",
        "#f5f5f5",
        "#000000",
    ),
    define_theme(
        "matte-black",
        ThemeMode::Dark,
        "#121212",
        "#bebebe",
        "#e68e0d",
        "#2a2a2a",
        "#1e1e1e",
        "#bebebe",
    ),
    define_theme(
        "miasma",
        ThemeMode::Dark,
        "#222222",
        "#c2c2b0",
        "#78824b",
        "#383838",
        "#2c2c2c",
        "#c2c2b0",
    ),
    define_theme(
        "nord",
        ThemeMode::Dark,
        "#2e3440",
        "#d8dee9",
        "#81a1c1",
        "#434c5e",
        "#3b4252",
        "#d8dee9",
    ),
    define_theme(
        "retro-82",
        ThemeMode::Dark,
        "#05182e",
        "#f6dcac",
        "#faa968",
        "#134e5a",
        "#0a2540",
        "#f6dcac",
    ),
    define_theme(
        "ristretto",
        ThemeMode::Dark,
        "#2c2525",
        "#e6d9db",
        "#f38d70",
        "#403e41",
        "#3d2f2a",
        "#e6d9db",
    ),
    define_theme(
        "rose-pine",
        ThemeMode::Light,
        "#faf4ed",
        "#575279",
        "#56949f",
        "#dfdad9",
        "#f2e9e1",
        "#575279",
    ),
    define_theme(
        "solitude",
        ThemeMode::Dark,
        "#101315",
        "#cacccc",
        "#798186",
        "#343d41",
        "#101315",
        "#a5aeb4",
    ),
    define_theme(
        "starship",
        ThemeMode::Dark,
        "#1c1c1e",
        "#f5f5f7",
        "#ff9f0a",
        "#3a3a3c",
        "#2c2c2e",
        "#ffffff",
    ),
    define_theme(
        "tokyo-night",
        ThemeMode::Dark,
        "#1a1b26",
        "#a9b1d6",
        "#7aa2f7",
        "#292e42",
        "#24283b",
        "#c0caf5",
    ),
    define_theme(
        "vantablack",
        ThemeMode::Dark,
        "#000000",
        "#ffffff",
        "#8d8d8d",
        "#1a1a1a",
        "#1a1a1a",
        "#ffffff",
    ),
    define_theme(
        "white",
        ThemeMode::Light,
        "#ffffff",
        "#000000",
        "#6e6e6e",
        "#c0c0c0",
        "#c0c0c0",
        "#000000",
    ),
];

pub const DEFAULT_THEME_NAME: &str = "tokyo-night";

pub fn find_theme_index(name: &str) -> Option<usize> {
    let trimmed = name.trim();
    THEMES
        .iter()
        .position(|t| t.name.eq_ignore_ascii_case(trimmed))
}

pub fn default_theme_index() -> usize {
    find_theme_index(DEFAULT_THEME_NAME).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoredMatch {
    pub index: usize,
    pub score: u32,
    pub match_indices: Vec<u32>,
}

pub fn rank_candidates<I, S>(query: &str, candidates: I, matcher: &mut Matcher) -> Vec<ScoredMatch>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return candidates
            .into_iter()
            .enumerate()
            .map(|(index, _)| ScoredMatch {
                index,
                score: 0,
                match_indices: Vec::new(),
            })
            .collect();
    }

    let pattern = Pattern::parse(trimmed, CaseMatching::Ignore, Normalization::Smart);
    let mut utf32_buf = Vec::new();
    let mut ranked = Vec::new();

    for (index, item) in candidates.into_iter().enumerate() {
        let text = item.as_ref();
        utf32_buf.clear();
        let haystack = Utf32Str::new(text, &mut utf32_buf);
        let mut indices = Vec::new();
        if let Some(score) = pattern.indices(haystack, matcher, &mut indices) {
            indices.sort_unstable();
            indices.dedup();
            ranked.push(ScoredMatch {
                index,
                score,
                match_indices: indices,
            });
        }
    }

    ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.index.cmp(&b.index)));
    ranked
}

pub fn rank_themes(query: &str, matcher: &mut Matcher) -> Vec<ScoredMatch> {
    let labels: Vec<String> = THEMES
        .iter()
        .map(|t| format!("{} {}", t.name, t.mode.as_str()))
        .collect();
    rank_candidates(query, &labels, matcher)
}
