//! Theme key set and the two built-in themes (`light` / `dark`).
//!
//! All colour literals live in this module (requirement 11, plan §5.3); the
//! drawing layer in M3 only reads a [`Theme`] value.

/// A 24-bit RGB colour (`0xRRGGBB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

impl Color {
    /// Builds a colour from 8-bit channels.
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }

    /// Red channel.
    pub const fn r(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    /// Green channel.
    pub const fn g(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    /// Blue channel.
    pub const fn b(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
}

/// Canonical key order shared by every theme.
pub const THEME_KEYS: [&str; 10] = [
    "background",
    "border",
    "input_text",
    "placeholder",
    "selected_background",
    "selected_text",
    "normal_text",
    "secondary_text",
    "highlight_match",
    "scrollbar",
];

/// Built-in theme names accepted in `general.theme`.
pub const THEME_NAMES: [&str; 2] = ["light", "dark"];

/// Fixed key set of colours used by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Window / dropdown background.
    pub background: Color,
    /// Window border.
    pub border: Color,
    /// Text typed into the search box.
    pub input_text: Color,
    /// Placeholder / input hint text.
    pub placeholder: Color,
    /// Background of the hovered (selected) row.
    pub selected_background: Color,
    /// Text of the hovered row.
    pub selected_text: Color,
    /// Text of a normal result row.
    pub normal_text: Color,
    /// Secondary text (paths, descriptions).
    pub secondary_text: Color,
    /// Highlight of matched characters.
    pub highlight_match: Color,
    /// Scrollbar thumb / track.
    pub scrollbar: Color,
    /// M24b-fix: status-line ERROR class red (one per built-in theme —
    /// 亮暗双刷). NOT part of the required 10-key [`THEME_KEYS`] contract
    /// (it stays out of `entries()`); exposed through `optional()` like the
    /// menu_* family, and the settings window reads ONLY this accessor
    /// (取色进闸门 — no red literal may appear outside this module).
    pub error_text: Color,
}

impl Theme {
    /// Built-in light theme.
    pub const fn light() -> Self {
        Self {
            background: Color::from_rgb(0xFF, 0xFF, 0xFF),
            border: Color::from_rgb(0xB0, 0xBC, 0xC9),
            input_text: Color::from_rgb(0x1F, 0x23, 0x28),
            placeholder: Color::from_rgb(0x8C, 0x95, 0x9F),
            selected_background: Color::from_rgb(0x25, 0x63, 0xEB),
            selected_text: Color::from_rgb(0xFF, 0xFF, 0xFF),
            normal_text: Color::from_rgb(0x1F, 0x23, 0x28),
            secondary_text: Color::from_rgb(0x57, 0x60, 0x6A),
            highlight_match: Color::from_rgb(0x09, 0x69, 0xDA),
            scrollbar: Color::from_rgb(0xC4, 0xCC, 0xD4),
            // Win11 light-theme error red family (readable on white).
            error_text: Color::from_rgb(0xC5, 0x0F, 0x1F),
        }
    }

    /// Built-in dark theme.
    pub const fn dark() -> Self {
        Self {
            background: Color::from_rgb(0x1F, 0x1F, 0x1F),
            border: Color::from_rgb(0x4C, 0x52, 0x5C),
            input_text: Color::from_rgb(0xE6, 0xE6, 0xE6),
            placeholder: Color::from_rgb(0x8A, 0x8A, 0x8A),
            selected_background: Color::from_rgb(0x25, 0x63, 0xEB),
            selected_text: Color::from_rgb(0xFF, 0xFF, 0xFF),
            normal_text: Color::from_rgb(0xE6, 0xE6, 0xE6),
            secondary_text: Color::from_rgb(0xA0, 0xA0, 0xA0),
            highlight_match: Color::from_rgb(0x58, 0xA6, 0xFF),
            scrollbar: Color::from_rgb(0x5A, 0x5A, 0x5A),
            // Win11 dark-theme error red family (readable on near-black).
            error_text: Color::from_rgb(0xF1, 0x70, 0x7A),
        }
    }

    /// Resolves a built-in theme name (`light` | `dark`).
    pub fn by_name(name: &str) -> Option<Self> {
        match name {
            "light" => Some(Self::light()),
            "dark" => Some(Self::dark()),
            _ => None,
        }
    }

    /// All `(key, colour)` pairs in canonical [`THEME_KEYS`] order.
    pub const fn entries(&self) -> [(&'static str, Color); 10] {
        [
            ("background", self.background),
            ("border", self.border),
            ("input_text", self.input_text),
            ("placeholder", self.placeholder),
            ("selected_background", self.selected_background),
            ("selected_text", self.selected_text),
            ("normal_text", self.normal_text),
            ("secondary_text", self.secondary_text),
            ("highlight_match", self.highlight_match),
            ("scrollbar", self.scrollbar),
        ]
    }

    /// Blends `a` toward `b` by `t` (0.0 = `a`, 1.0 = `b`). Used to derive
    /// subtle surfaces (input area, separators, inactive borders) from the
    /// theme without adding hard-coded colours outside this module.
    pub fn blend(a: Color, b: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
        Color::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
    }

    /// Subtle tinted background for the search/title area.
    pub fn input_background(&self) -> Color {
        Self::blend(self.background, self.border, 0.16)
    }

    /// Separator line between the search area and the result list.
    pub fn separator(&self) -> Color {
        Self::blend(self.background, self.border, 0.75)
    }

    /// Border colour for the active (focused) popup.
    pub fn active_border(&self) -> Color {
        self.selected_background
    }

    /// Reserved optional palette keys for phase-2 leading row icons. They are
    /// NOT part of the required [`THEME_KEYS`] contract (which stays 10 keys);
    /// `optional()` resolves them with theme-derived fallbacks so adding
    /// explicit icon colours later does not break existing themes.
    /// Docs: `readme-theme.md`.
    pub const fn icon_background_key() -> &'static str {
        "icon_background"
    }

    /// Reserved optional palette key for phase-2 leading row icons.
    pub const fn icon_foreground_key() -> &'static str {
        "icon_foreground"
    }

    /// Reserved optional palette key for the pinned-row tint (M7/T3). Not
    /// part of the required 10-key contract; `optional()` resolves it from
    /// the theme so pinned rows never need a hard-coded colour.
    pub const fn pinned_background_key() -> &'static str {
        "pinned_background"
    }

    /// M8/C2: contrast step for the pinned-row tint. Raised one notch from
    /// the M7/T3 value (0.12) after round-3 user feedback ("偏淡"); the
    /// mechanism stays a per-theme derived blend, no palette literals.
    pub const PINNED_BLEND: f32 = 0.20;

    /// Row background for pinned rows: a push from the theme background
    /// toward the selection colour. Light and dark each derive their own
    /// tint (no shared literal).
    pub fn pinned_background(&self) -> Color {
        Self::blend(
            self.background,
            self.selected_background,
            Self::PINNED_BLEND,
        )
    }

    /// Reserved optional palette key for the scrollbar hover state (M8/C1).
    /// Not part of the required 10-key contract; `optional()` resolves it
    /// from the theme so hovering thumb/track needs no hard-coded colour.
    pub const fn scrollbar_hover_key() -> &'static str {
        "scrollbar_hover"
    }

    /// M8/C1: hover feedback colour for the scrollbar. Derived symmetrically:
    /// toward `normal_text`, which darkens the light theme's grey thumb and
    /// lightens the dark theme's grey thumb (visible in both, no literals).
    pub const SCROLLBAR_HOVER_SHIFT: f32 = 0.28;

    pub fn scrollbar_hover(&self) -> Color {
        Self::blend(
            self.scrollbar,
            self.normal_text,
            Self::SCROLLBAR_HOVER_SHIFT,
        )
    }

    /// M24f/P2: optional palette keys for the settings window's LEFT nav
    /// column — a panel face under the tab/复位 buttons plus a 1px vertical
    /// separator between nav and content. Neither joins the required 10-key
    /// contract; both DERIVE from background→border, the same symmetric push
    /// the input face uses (亮=略深 / 暗=略亮 — zero hard-coded RGB).
    pub const fn settings_panel_key() -> &'static str {
        "settings_panel"
    }

    /// The separator line one notch deeper than the panel face (同色键加深一档).
    pub const fn settings_separator_key() -> &'static str {
        "settings_separator"
    }

    /// Blend pushes (panel matches the input-face precedent; the separator
    /// sits mid-way to the border).
    pub const SETTINGS_PANEL_SHIFT: f32 = 0.16;
    pub const SETTINGS_SEPARATOR_SHIFT: f32 = 0.45;

    pub fn settings_panel(&self) -> Color {
        Self::blend(self.background, self.border, Self::SETTINGS_PANEL_SHIFT)
    }

    pub fn settings_separator(&self) -> Color {
        Self::blend(self.background, self.border, Self::SETTINGS_SEPARATOR_SHIFT)
    }

    /// Derived icon-slot background (used until an explicit optional key exists).
    pub fn icon_background(&self) -> Color {
        Self::blend(self.background, self.border, 0.10)
    }

    /// Derived icon foreground (used until an explicit optional key exists).
    pub fn icon_foreground(&self) -> Color {
        self.selected_background
    }

    /// M13/I3: the six optional menu-surface keys (owner-draw menus). None of
    /// them joins the required [`THEME_KEYS`] contract (which stays 10 keys);
    /// every default below is DERIVED from the required palette, so light and
    /// dark each get their own values with zero hard-coded literals outside
    /// this module (grep colour gate covers `menu.rs` too).
    pub const fn menu_bg_key() -> &'static str {
        "menu_bg"
    }

    /// Menu row text (enabled items).
    pub const fn menu_text_key() -> &'static str {
        "menu_text"
    }

    /// Menu row text (disabled/grayed items).
    pub const fn menu_disabled_text_key() -> &'static str {
        "menu_disabled_text"
    }

    /// Thin separator line between menu groups (M13/I3: 细线, not a band).
    pub const fn menu_separator_key() -> &'static str {
        "menu_separator"
    }

    /// Highlighted (hover/selected) menu row background.
    pub const fn menu_hover_bg_key() -> &'static str {
        "menu_hover_bg"
    }

    /// Highlighted (hover/selected) menu row text.
    pub const fn menu_hover_text_key() -> &'static str {
        "menu_hover_text"
    }

    /// Push of the separator line toward the text colour (visible thin line in
    /// BOTH themes: dark gets a grey-white hairline, light a darker grey).
    pub const MENU_SEPARATOR_PUSH: f32 = 0.35;

    pub fn menu_bg(&self) -> Color {
        self.background
    }

    pub fn menu_text(&self) -> Color {
        self.normal_text
    }

    pub fn menu_disabled_text(&self) -> Color {
        self.secondary_text
    }

    pub fn menu_separator(&self) -> Color {
        Self::blend(self.border, self.normal_text, Self::MENU_SEPARATOR_PUSH)
    }

    pub fn menu_hover_bg(&self) -> Color {
        self.selected_background
    }

    pub fn menu_hover_text(&self) -> Color {
        self.selected_text
    }

    /// Looks up an optional/reserved key, falling back to derived theme colours.
    /// M24b-fix: optional palette key for the status-line ERROR class red
    /// (settings window). Stays OUT of the required 10-key contract; both
    /// built-in themes carry their own red (亮暗双刷), defined only HERE.
    pub const fn error_text_key() -> &'static str {
        "error_text"
    }

    pub fn optional(&self, key: &str) -> Option<Color> {
        match key {
            k if k == Self::icon_background_key() => Some(self.icon_background()),
            k if k == Self::icon_foreground_key() => Some(self.icon_foreground()),
            k if k == Self::pinned_background_key() => Some(self.pinned_background()),
            k if k == Self::scrollbar_hover_key() => Some(self.scrollbar_hover()),
            k if k == Self::error_text_key() => Some(self.error_text),
            k if k == Self::menu_bg_key() => Some(self.menu_bg()),
            k if k == Self::menu_text_key() => Some(self.menu_text()),
            k if k == Self::menu_disabled_text_key() => Some(self.menu_disabled_text()),
            k if k == Self::menu_separator_key() => Some(self.menu_separator()),
            k if k == Self::menu_hover_bg_key() => Some(self.menu_hover_bg()),
            k if k == Self::menu_hover_text_key() => Some(self.menu_hover_text()),
            k if k == Self::settings_panel_key() => Some(self.settings_panel()),
            k if k == Self::settings_separator_key() => Some(self.settings_separator()),
            _ => self.get(key),
        }
    }

    /// Looks up a colour by its canonical key.
    pub fn get(&self, key: &str) -> Option<Color> {
        self.entries()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, c)| *c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn luminance(c: Color) -> u32 {
        (c.r() as u32) * 299 + (c.g() as u32) * 587 + (c.b() as u32) * 114
    }

    #[test]
    fn both_themes_expose_the_same_key_set() {
        let light_keys: Vec<&str> = Theme::light().entries().iter().map(|(k, _)| *k).collect();
        let dark_keys: Vec<&str> = Theme::dark().entries().iter().map(|(k, _)| *k).collect();
        assert_eq!(light_keys, THEME_KEYS);
        assert_eq!(dark_keys, THEME_KEYS);
        let unique: BTreeSet<&str> = light_keys.iter().copied().collect();
        assert_eq!(unique.len(), THEME_KEYS.len());
    }

    #[test]
    fn every_key_is_present_and_non_empty() {
        for theme in [Theme::light(), Theme::dark()] {
            let entries = theme.entries();
            assert_eq!(entries.len(), 10);
            for (key, color) in entries {
                assert!(!key.is_empty(), "empty key name");
                assert_eq!(theme.get(key), Some(color));
                // Color(0) is reserved as "unset"; no built-in theme uses it.
                assert_ne!(color, Color(0), "unset colour for key {key}");
                assert!(color.0 <= 0x00FF_FFFF, "colour out of RGB range for {key}");
            }
        }
    }

    #[test]
    fn light_and_dark_have_distinct_backgrounds_and_text() {
        let light = Theme::light();
        let dark = Theme::dark();
        assert_ne!(light.background, dark.background);
        assert_ne!(light.normal_text, dark.normal_text);
        assert!(luminance(light.background) > luminance(light.normal_text));
        assert!(luminance(dark.background) < luminance(dark.normal_text));
    }

    #[test]
    fn color_channels_match_hex_construction() {
        let c = Color::from_rgb(0x25, 0x63, 0xEB);
        assert_eq!(c.0, 0x25_63EB);
        assert_eq!((c.r(), c.g(), c.b()), (0x25, 0x63, 0xEB));
    }

    #[test]
    fn blend_mixes_channels_and_derives_surfaces() {
        let a = Color::from_rgb(0, 0, 0);
        let b = Color::from_rgb(100, 200, 50);
        assert_eq!(Theme::blend(a, b, 0.0), a);
        assert_eq!(Theme::blend(a, b, 1.0), b);
        assert_eq!(Theme::blend(a, b, 0.5), Color::from_rgb(50, 100, 25));
        let light = Theme::light();
        assert_ne!(light.input_background(), light.background);
        assert_ne!(light.border, Color(0));
        assert_eq!(light.active_border(), light.selected_background);
    }

    #[test]
    fn by_name_resolves_builtins_and_rejects_unknown() {
        assert_eq!(Theme::by_name("light"), Some(Theme::light()));
        assert_eq!(Theme::by_name("dark"), Some(Theme::dark()));
        assert_eq!(Theme::by_name("blue"), None);
    }

    #[test]
    fn m8c1_scrollbar_hover_is_derived_for_both_themes() {
        // Optional-key mechanism: derived per theme, never Color(0), distinct
        // from the base scrollbar colour, resolvable through optional().
        for theme in [Theme::light(), Theme::dark()] {
            let hover = theme.scrollbar_hover();
            assert_ne!(hover, Color(0));
            assert_ne!(
                hover, theme.scrollbar,
                "hover must be a visible state change"
            );
            assert_eq!(
                hover,
                Theme::blend(
                    theme.scrollbar,
                    theme.normal_text,
                    Theme::SCROLLBAR_HOVER_SHIFT
                )
            );
            assert_eq!(
                theme.optional(Theme::scrollbar_hover_key()),
                Some(hover),
                "optional key resolves the derived colour"
            );
            // 10-key required contract untouched.
            assert_eq!(theme.entries().len(), THEME_KEYS.len());
        }
        assert_ne!(
            Theme::light().scrollbar_hover(),
            Theme::dark().scrollbar_hover(),
            "each theme derives its own hover colour"
        );
    }

    #[test]
    fn m24f_settings_panel_and_separator_are_derived_optional_keys() {
        // M24f/P2: the settings nav column sits on a PANEL surface and the
        // nav/content split rides a 1px SEPARATOR line. Both must be
        // OPTIONAL theme keys resolved by derivation from the required
        // palette (亮=略深 / 暗=略亮 — the same symmetric blend direction the
        // input face uses), never hard-coded RGB, and never inside the
        // required 10-key contract. Written red-first against the CURRENT
        // build: `optional()` returns None for both keys today.
        for theme in [Theme::light(), Theme::dark()] {
            let panel = theme
                .optional("settings_panel")
                .expect("settings_panel optional key resolves");
            let sep = theme
                .optional("settings_separator")
                .expect("settings_separator optional key resolves");
            assert_ne!(panel, Color(0));
            assert_ne!(sep, Color(0));
            assert_ne!(panel, theme.background, "panel must read distinct");
            assert_ne!(sep, theme.background, "separator must read distinct");
            assert_ne!(panel, sep, "line deeper than the panel face");
            // 同色键加深一档: both derive from ONE direction
            // (background→border); the separator rides the DEEPER blend,
            // so its distance from the background is strictly larger while
            // staying short of the border itself. Both are pure colour
            // facts testable through the existing blend funnel.
            let luma = |c: Color| c.r() as i64 + c.g() as i64 + c.b() as i64;
            let dist = |a: Color, b: Color| (luma(a) - luma(b)).abs();
            assert!(
                dist(sep, theme.background) > dist(panel, theme.background),
                "separator one notch deeper than the panel"
            );
            assert_ne!(sep, theme.border, "separator stays between bg and border");
            // Green-phase pin: BOTH derivations are the explicit blend funnel
            // through the key constants — no other colour source is allowed.
            assert_eq!(
                panel,
                Theme::blend(theme.background, theme.border, Theme::SETTINGS_PANEL_SHIFT)
            );
            assert_eq!(
                sep,
                Theme::blend(
                    theme.background,
                    theme.border,
                    Theme::SETTINGS_SEPARATOR_SHIFT
                )
            );
            // notch order panel < separator < full border (compile-time fact)
            const _: () = assert!(
                Theme::SETTINGS_PANEL_SHIFT < Theme::SETTINGS_SEPARATOR_SHIFT
                    && Theme::SETTINGS_SEPARATOR_SHIFT < 1.0
            );
            assert_eq!(
                Theme::settings_panel_key(),
                "settings_panel",
                "key surface pinned (settings.rs paints through it)"
            );
            assert_eq!(
                Theme::settings_separator_key(),
                "settings_separator",
                "key surface pinned"
            );
            // Required 10-key contract untouched by the new optional keys.
            assert_eq!(theme.entries().len(), THEME_KEYS.len());
        }
        assert_ne!(
            Theme::light().optional("settings_panel"),
            Theme::dark().optional("settings_panel"),
            "each theme derives its own panel colour"
        );
        assert_ne!(
            Theme::light().optional("settings_separator"),
            Theme::dark().optional("settings_separator"),
            "each theme derives its own separator colour"
        );
    }

    #[test]
    fn pinned_background_is_derived_for_both_themes() {
        // M7/T3: the pinned tint must exist for every built-in theme, differ
        // from both surfaces it sits between, and resolve through the
        // optional-key lookup (no hard-coded literals outside this module).
        for theme in [Theme::light(), Theme::dark()] {
            let tint = theme.pinned_background();
            assert_ne!(tint, Color(0));
            assert_ne!(tint, theme.background, "tint must be perceivable");
            assert_ne!(tint, theme.selected_background);
            assert_eq!(theme.optional(Theme::pinned_background_key()), Some(tint));
            // Required 10-key contract untouched by the optional key.
            assert_eq!(theme.entries().len(), THEME_KEYS.len());
        }
        // M8/C2: the contrast step must sit at the documented 0.20 blend and
        // be strictly stronger than the M7 value it replaces.
        for theme in [Theme::light(), Theme::dark()] {
            assert_eq!(
                theme.pinned_background(),
                Theme::blend(theme.background, theme.selected_background, 0.20),
                "M8/C2 pinned blend is 0.20"
            );
            let old = Theme::blend(theme.background, theme.selected_background, 0.12);
            let dist = |c: Color| -> i32 {
                (c.r() as i32 - theme.background.r() as i32).abs()
                    + (c.g() as i32 - theme.background.g() as i32).abs()
                    + (c.b() as i32 - theme.background.b() as i32).abs()
            };
            assert!(
                dist(theme.pinned_background()) > dist(old),
                "M8/C2 tint must be one contrast step stronger"
            );
        }
        assert_ne!(
            Theme::light().pinned_background(),
            Theme::dark().pinned_background(),
            "each theme derives its own tint"
        );
    }

    #[test]
    fn optional_icon_keys_resolve_without_changing_required_set() {
        for theme in [Theme::light(), Theme::dark()] {
            // Required 10-key contract is unchanged.
            assert_eq!(theme.entries().len(), THEME_KEYS.len());
            let bg = theme
                .optional(Theme::icon_background_key())
                .expect("icon_background optional key");
            assert_ne!(bg, Color(0));
            assert_eq!(bg, theme.icon_background());
            assert_ne!(bg, theme.background);
            let fg = theme
                .optional(Theme::icon_foreground_key())
                .expect("icon_foreground optional key");
            assert_eq!(fg, theme.selected_background);
            assert_eq!(theme.optional("missing_optional_key"), None);
            // Required keys still resolve through optional() as well.
            assert_eq!(theme.optional("background"), Some(theme.background));
        }
    }

    /// M13/I3: the six menu-surface optional keys resolve for BOTH built-in
    /// themes, are derived (never the unset sentinel), and the required
    /// 10-key contract stays intact.
    #[test]
    fn m13i3_menu_optional_keys_derive_for_both_themes() {
        for theme in [Theme::light(), Theme::dark()] {
            assert_eq!(theme.entries().len(), THEME_KEYS.len());
            assert_eq!(theme.optional(Theme::menu_bg_key()), Some(theme.menu_bg()));
            assert_eq!(
                theme.optional(Theme::menu_text_key()),
                Some(theme.menu_text())
            );
            assert_eq!(
                theme.optional(Theme::menu_disabled_text_key()),
                Some(theme.menu_disabled_text())
            );
            assert_eq!(
                theme.optional(Theme::menu_separator_key()),
                Some(theme.menu_separator())
            );
            assert_eq!(
                theme.optional(Theme::menu_hover_bg_key()),
                Some(theme.menu_hover_bg())
            );
            assert_eq!(
                theme.optional(Theme::menu_hover_text_key()),
                Some(theme.menu_hover_text())
            );
            // Derived, not sentinel, and distinct roles (I3 render target:
            // dark = 暗底白字细灰白线, light = 反之).
            for c in [
                theme.menu_bg(),
                theme.menu_text(),
                theme.menu_disabled_text(),
                theme.menu_separator(),
                theme.menu_hover_bg(),
                theme.menu_hover_text(),
            ] {
                assert_ne!(c, Color(0));
            }
            assert_ne!(theme.menu_bg(), theme.menu_text());
            assert_ne!(theme.menu_separator(), theme.menu_bg());
            // The separator is a push from the border toward the text colour:
            // strictly between the two endpoints in luminance terms (thin line
            // visible on the menu background in both themes).
            let sep = theme.menu_separator();
            let lum = |c: Color| (c.r() as i32) * 299 + (c.g() as i32) * 587 + (c.b() as i32) * 114;
            let (b, t, s) = (lum(theme.border), lum(theme.normal_text), lum(sep));
            assert!(
                (b <= s && s <= t) || (t <= s && s <= b),
                "separator must sit between border and text luminance"
            );
            assert_eq!(theme.menu_hover_bg(), theme.selected_background);
            assert_eq!(theme.menu_hover_text(), theme.selected_text);
        }
        // light/dark derive different surfaces (no shared literal).
        assert_ne!(
            Theme::light().menu_separator(),
            Theme::dark().menu_separator()
        );
    }

    /// M24b-fix: the status-line ERROR red — 亮暗双刷 (each built-in theme
    /// carries its OWN red), red-dominant (real red, not grey), clearly
    /// readable against both backgrounds, and exposed through `optional()`
    /// WITHOUT joining the required 10-key contract.
    #[test]
    fn m24bfix_error_text_is_a_readable_red_in_both_themes() {
        let luma = |c: Color| c.r() as i32 + c.g() as i32 + c.b() as i32;
        let light = Theme::light();
        let dark = Theme::dark();
        assert_ne!(light.error_text, dark.error_text, "双刷：两套红");
        for theme in [light, dark] {
            let red = theme.error_text;
            // red-dominant hue (the R channel leads both others).
            assert!(
                red.r() > red.g() && red.r() > red.b(),
                "error_text must read RED: {red:?}"
            );
            // the class must be distinguishable from every text colour the
            // status line shares the window with.
            assert_ne!(red, theme.secondary_text);
            assert_ne!(red, theme.normal_text);
            // readability: strong contrast against the window background
            // (light: dark red on white, dark: light red on near-black).
            assert!(
                (luma(red) - luma(theme.background)).abs() >= 200,
                "error_text must separate from the background: {red:?} vs {:?}",
                theme.background
            );
            // optional() exposure without touching the required set.
            assert_eq!(theme.optional(Theme::error_text_key()), Some(red));
            assert_eq!(theme.entries().len(), THEME_KEYS.len());
            assert!(
                !theme.entries().iter().any(|(k, _)| *k == "error_text"),
                "error_text must stay OUT of the 10-key contract"
            );
        }
    }
}
