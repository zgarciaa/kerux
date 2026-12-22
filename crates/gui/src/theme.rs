//! The light and dark themes: one [`Palette`] each, mapped onto
//! gpui-component's theme. Views read the colors from `cx.theme()`, never
//! from here. Every text and background pair the app draws is checked
//! against WCAG AA in the tests.

use std::rc::Rc;

use gpui_kit::component::highlighter::HighlightThemeStyle;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, SharedString, WindowAppearance, px};
use kerux_core::app::{Settings, ThemeChoice};
use kerux_core::view::response::StatusClass;

/// The colors of a theme, as `#rrggbb`. What gpui-component derives from
/// these (a hovered menu item, a table stripe) is not listed.
struct Palette {
    name: &'static str,
    mode: ThemeMode,

    /// The request and the response.
    background: &'static str,
    /// Around them: the title bar, the sidebar and the tab bar.
    chrome: &'static str,
    /// Menus and dialogs.
    popover: &'static str,
    foreground: &'static str,
    /// Text that says less: hints, inactive tabs, JSON punctuation.
    muted_foreground: &'static str,
    /// Lines between areas: decoration, so without a contrast minimum.
    border: &'static str,
    /// The outline of an input, which is what shows where it is.
    input: &'static str,

    /// Send, the focus ring, the caret, links and the divider being dragged.
    primary: &'static str,
    primary_hover: &'static str,
    primary_active: &'static str,
    primary_foreground: &'static str,
    /// Quiet buttons, and hovered or selected ones.
    secondary: &'static str,
    secondary_hover: &'static str,
    secondary_active: &'static str,
    /// The hovered item of a menu or a list.
    accent: &'static str,
    /// Selected text.
    selection: &'static str,
    danger: &'static str,
    danger_hover: &'static str,
    danger_active: &'static str,
    danger_foreground: &'static str,
    scrollbar_thumb: &'static str,

    /// Colored text: methods, statuses and JSON values.
    red: &'static str,
    green: &'static str,
    blue: &'static str,
    yellow: &'static str,
    magenta: &'static str,
    cyan: &'static str,
}

const LIGHT: Palette = Palette {
    name: "Kerux Light",
    mode: ThemeMode::Light,
    background: "#ffffff",
    chrome: "#f1f4f6",
    popover: "#ffffff",
    foreground: "#1b2430",
    muted_foreground: "#566173",
    border: "#d9dfe6",
    input: "#828d9c",
    primary: "#0b6b63",
    primary_hover: "#095a53",
    primary_active: "#074a44",
    primary_foreground: "#ffffff",
    secondary: "#e7ecf0",
    secondary_hover: "#dde4ea",
    secondary_active: "#d2dae2",
    accent: "#dcecea",
    selection: "#b9dfdb",
    danger: "#c02626",
    danger_hover: "#a92020",
    danger_active: "#911a1a",
    danger_foreground: "#ffffff",
    scrollbar_thumb: "#828d9c",
    red: "#b42318",
    green: "#1a7032",
    blue: "#0b5cad",
    yellow: "#845400",
    magenta: "#8b3fb0",
    cyan: "#0b6a7c",
};

const DARK: Palette = Palette {
    name: "Kerux Dark",
    mode: ThemeMode::Dark,
    background: "#151a21",
    chrome: "#0f1318",
    popover: "#1b212a",
    foreground: "#e3e8ee",
    muted_foreground: "#9aa6b5",
    border: "#2c3541",
    input: "#6b7889",
    primary: "#3fc1b0",
    primary_hover: "#5acdbe",
    primary_active: "#33a596",
    primary_foreground: "#06211e",
    secondary: "#252d38",
    secondary_hover: "#2e3744",
    secondary_active: "#384251",
    accent: "#22373a",
    selection: "#1f4f4c",
    danger: "#f47067",
    danger_hover: "#f68880",
    danger_active: "#e0584f",
    danger_foreground: "#2b0806",
    scrollbar_thumb: "#6b7889",
    red: "#ff8a80",
    green: "#6cc784",
    blue: "#79b8ff",
    yellow: "#e0b050",
    magenta: "#d2a0f0",
    cyan: "#5cc8d8",
};

impl Palette {
    /// The palette as a gpui-component theme.
    fn config(&self) -> ThemeConfig {
        let color = |hex: &'static str| Some(SharedString::from(hex));
        let mut config = ThemeConfig::default();
        config.name = self.name.into();
        config.mode = self.mode;
        config.radius = Some(4);
        config.radius_lg = Some(6);

        let c = &mut config.colors;
        c.background = color(self.background);
        c.foreground = color(self.foreground);
        c.muted = color(self.secondary);
        c.muted_foreground = color(self.muted_foreground);
        c.border = color(self.border);
        c.input = color(self.input);
        c.window_border = color(self.border);

        c.title_bar = color(self.chrome);
        c.title_bar_border = color(self.border);
        c.sidebar = color(self.chrome);
        c.sidebar_foreground = color(self.foreground);
        c.sidebar_border = color(self.border);
        c.tab_bar = color(self.chrome);
        c.tab = color(self.chrome);
        c.tab_foreground = color(self.muted_foreground);
        c.tab_active = color(self.background);
        c.tab_active_foreground = color(self.foreground);
        c.popover = color(self.popover);
        c.popover_foreground = color(self.foreground);

        c.primary = color(self.primary);
        c.primary_hover = color(self.primary_hover);
        c.primary_active = color(self.primary_active);
        c.primary_foreground = color(self.primary_foreground);
        c.ring = color(self.primary);
        c.caret = color(self.primary);
        c.drag_border = color(self.primary);
        c.link = color(self.primary);
        c.secondary = color(self.secondary);
        c.secondary_hover = color(self.secondary_hover);
        c.secondary_active = color(self.secondary_active);
        c.secondary_foreground = color(self.foreground);
        c.accent = color(self.accent);
        c.accent_foreground = color(self.foreground);
        c.selection = color(self.selection);
        c.danger = color(self.danger);
        c.danger_hover = color(self.danger_hover);
        c.danger_active = color(self.danger_active);
        c.danger_foreground = color(self.danger_foreground);
        c.scrollbar_thumb = color(self.scrollbar_thumb);
        c.scrollbar_thumb_hover = color(self.muted_foreground);

        c.success = color(self.green);
        c.warning = color(self.yellow);
        c.info = color(self.cyan);
        config.highlight = Some(self.highlight());
        config
    }

    /// The code editor's colors (the body editor): its background and line
    /// numbers, and a color per kind of token, all from the palette. Token
    /// names are Tree-sitter's captures; a name like `string.special.key`
    /// falls back to `string.special`, then `string`.
    fn highlight(&self) -> HighlightThemeStyle {
        // `ThemeStyle` is built only by deserializing it, as from a theme
        // file. GPUI re-exports serde_json for this.
        use gpui_kit::private::serde_json::{self, json};
        let token = |color: &str| json!({ "color": color });
        let style = json!({
            "editor.background": self.background,
            "editor.foreground": self.foreground,
            "editor.active_line.background": self.secondary,
            "editor.line_number": self.muted_foreground,
            "editor.active_line_number": self.foreground,
            "syntax": {
                // JSON keys, XML attribute names.
                "property": token(self.blue),
                "attribute": token(self.blue),
                "tag": token(self.blue),
                "string": token(self.green),
                "string.escape": token(self.cyan),
                "string.special": token(self.cyan),
                "number": token(self.yellow),
                "boolean": token(self.magenta),
                "constant": token(self.magenta),
                "keyword": token(self.magenta),
                "type": token(self.magenta),
                "operator": token(self.muted_foreground),
                "punctuation": token(self.muted_foreground),
                "comment": token(self.muted_foreground),
                "embedded": token(self.muted_foreground),
                "label": token(self.yellow),
            },
        });
        serde_json::from_value(style).expect("the palette's colors are #rrggbb")
    }

    /// The colored text, which a `ThemeConfig` only takes from a file.
    fn set_base_colors(&self, theme: &mut Theme) {
        let color = |hex| Hsla::from(Rgba::try_from(hex).expect("a palette has #rrggbb colors"));
        theme.red = color(self.red);
        theme.green = color(self.green);
        theme.blue = color(self.blue);
        theme.yellow = color(self.yellow);
        theme.magenta = color(self.magenta);
        theme.cyan = color(self.cyan);
    }
}

/// Registers the two themes. Call once, after `gpui_kit::init`; [`apply`]
/// shows one of them.
pub(crate) fn install(cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.light_theme = Rc::new(LIGHT.config());
    theme.dark_theme = Rc::new(DARK.config());
}

/// Applies the theme and text size of `settings`. `system` is the OS
/// appearance, which the `system` theme follows.
pub(crate) fn apply(settings: &Settings, system: WindowAppearance, cx: &mut App) {
    let mode = match settings.theme {
        ThemeChoice::System => system.into(),
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
    };
    Theme::change(mode, None, cx);
    let size = f32::from(settings.effective_font_size());
    let palette = if mode.is_dark() { &DARK } else { &LIGHT };
    Theme::update(cx, |theme| {
        palette.set_base_colors(theme);
        theme.font_size = px(size);
        theme.mono_font_size = px(size - 1.);
    });
}

/// The color of an HTTP method's name.
pub(crate) fn method_color(method: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    match method {
        "GET" => theme.green,
        "POST" => theme.yellow,
        "PUT" => theme.blue,
        "PATCH" => theme.magenta,
        "DELETE" => theme.red,
        _ => theme.muted_foreground,
    }
}

/// The color of a response's status.
pub(crate) fn status_color(class: StatusClass, cx: &App) -> Hsla {
    let theme = cx.theme();
    match class {
        StatusClass::Success => theme.green,
        StatusClass::Redirect => theme.blue,
        StatusClass::ClientError => theme.yellow,
        StatusClass::ServerError => theme.red,
        StatusClass::Other => theme.muted_foreground,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;

    /// WCAG AA: text, and the parts of the UI needed to understand it.
    const TEXT: f64 = 4.5;
    const ELEMENT: f64 = 3.0;

    fn luminance(color: Rgba) -> f64 {
        let linear = |c: f32| {
            let c = f64::from(c);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    /// The WCAG contrast ratio of two opaque colors.
    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// `top`, which can be translucent, over the opaque `under`.
    fn over(top: Hsla, under: Rgba) -> Rgba {
        let top = Rgba::from(top);
        let mix = |t: f32, u: f32| t * top.a + u * (1. - top.a);
        Rgba {
            r: mix(top.r, under.r),
            g: mix(top.g, under.g),
            b: mix(top.b, under.b),
            a: 1.,
        }
    }

    #[test]
    fn contrast_of_known_pairs() {
        let gray = gpui_kit::rgb(0x767676);
        let (black, white) = (gpui_kit::rgb(0x000000), gpui_kit::rgb(0xffffff));
        assert!((contrast(black, white) - 21.).abs() < 1e-3);
        assert!((contrast(gray, white) - 4.54).abs() < 0.01);
    }

    /// Checks the resolved theme, so the colors gpui-component derives count
    /// too.
    #[gpui_kit::test]
    fn both_themes_pass_wcag_aa(cx: &mut TestAppContext) {
        cx.update(crate::init);
        for (choice, name) in [
            (ThemeChoice::Light, LIGHT.name),
            (ThemeChoice::Dark, DARK.name),
        ] {
            let settings = Settings {
                theme: choice,
                ..Settings::default()
            };
            cx.update(|cx| {
                apply(&settings, WindowAppearance::Light, cx);
                let t = cx.theme();
                assert_eq!(*t.theme_name(), name);
                let base = Rgba::from(t.background);
                let chrome = Rgba::from(t.sidebar);
                let popover = Rgba::from(t.popover);
                let input = over(t.input_background(), base);

                let mut pairs = Vec::new();
                // Text.
                for (on, under) in [
                    ("background", base),
                    ("input", input),
                    ("chrome", chrome),
                    ("popover", popover),
                ] {
                    for (text, color) in [
                        ("foreground", t.foreground),
                        ("muted", t.muted_foreground),
                        ("link", t.link),
                        ("red", t.red),
                        ("green", t.green),
                        ("blue", t.blue),
                        ("yellow", t.yellow),
                        ("magenta", t.magenta),
                        ("cyan", t.cyan),
                    ] {
                        pairs.push((format!("{text} on {on}"), color, under, TEXT));
                    }
                }
                for (text, color, under) in [
                    ("title bar", t.foreground, t.title_bar),
                    ("sidebar", t.sidebar_foreground, t.sidebar),
                    ("tab", t.tab_foreground, t.tab),
                    ("active tab", t.tab_active_foreground, t.tab_active),
                    ("popover", t.popover_foreground, t.popover),
                    ("menu item", t.accent_foreground, t.accent),
                    ("selection", t.foreground, t.selection),
                    ("primary", t.primary_foreground, t.primary),
                    ("primary hover", t.primary_foreground, t.primary_hover),
                    ("primary active", t.primary_foreground, t.primary_active),
                    ("secondary", t.secondary_foreground, t.secondary),
                    ("secondary hover", t.secondary_foreground, t.secondary_hover),
                    (
                        "secondary active",
                        t.secondary_foreground,
                        t.secondary_active,
                    ),
                    ("muted on secondary", t.muted_foreground, t.secondary),
                    ("danger", t.danger_foreground, t.danger),
                    ("danger hover", t.danger_foreground, t.danger_hover),
                    ("danger active", t.danger_foreground, t.danger_active),
                    ("button", t.button_foreground, t.button),
                    ("button hover", t.button_foreground, t.button_hover),
                    ("button active", t.button_foreground, t.button_active),
                ] {
                    pairs.push((text.to_owned(), color, over(under, base), TEXT));
                }
                // UI elements.
                for (on, under) in [("background", base), ("chrome", chrome)] {
                    for (element, color) in [
                        ("input border", t.input),
                        ("focus ring", t.ring),
                        ("dragged divider", t.drag_border),
                        ("primary button", t.primary),
                        ("scrollbar thumb", t.scrollbar_thumb),
                        ("scrollbar thumb hover", t.scrollbar_thumb_hover),
                    ] {
                        pairs.push((format!("{element} on {on}"), color, under, ELEMENT));
                    }
                }
                pairs.push(("caret".into(), t.caret, input, ELEMENT));
                // The code editor: every token, on a line and on the line
                // with the cursor.
                let code = &t.highlight_theme.style;
                let editor = Rgba::from(code.editor_background.expect("set"));
                let line = over(code.editor_active_line.expect("set"), editor);
                for (on, under) in [("editor", editor), ("active line", line)] {
                    let tokens = [
                        "property",
                        "attribute",
                        "tag",
                        "string",
                        "string.escape",
                        "string.special",
                        "number",
                        "boolean",
                        "constant",
                        "keyword",
                        "type",
                        "operator",
                        "punctuation",
                        "comment",
                        "embedded",
                        "label",
                    ];
                    for name in tokens {
                        let color = code.syntax.style(name).and_then(|s| s.color);
                        let color = color.unwrap_or_else(|| panic!("{name} has a color"));
                        pairs.push((format!("{name} on {on}"), color, under, TEXT));
                    }
                    let numbers = [
                        ("line number", code.editor_line_number),
                        ("active line number", code.editor_active_line_number),
                        ("code", code.editor_foreground),
                    ];
                    for (text, color) in numbers {
                        pairs.push((format!("{text} on {on}"), color.expect("set"), under, TEXT));
                    }
                }

                let failed: Vec<String> = pairs
                    .into_iter()
                    .filter_map(|(pair, color, under, min)| {
                        let ratio = contrast(over(color, under), under);
                        (ratio < min).then(|| format!("{pair}: {ratio:.2} < {min}"))
                    })
                    .collect();
                assert!(failed.is_empty(), "{name}:\n{}", failed.join("\n"));
            });
        }
    }

    #[gpui_kit::test]
    fn the_system_theme_follows_the_os(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let dark = |theme, system, cx: &mut TestAppContext| {
            let settings = Settings {
                theme,
                font_size: 18,
            };
            cx.update(|cx| {
                apply(&settings, system, cx);
                assert_eq!(cx.theme().font_size, px(18.));
                cx.theme().is_dark()
            })
        };
        use WindowAppearance::{Dark, Light};
        assert!(dark(ThemeChoice::System, Dark, cx));
        assert!(!dark(ThemeChoice::System, Light, cx));
        assert!(!dark(ThemeChoice::Light, Dark, cx));
        assert!(dark(ThemeChoice::Dark, Light, cx));
    }
}
