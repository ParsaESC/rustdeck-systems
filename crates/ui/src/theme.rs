//! Validation for the shipped RustyFiles theme (`packaging/RustDeck/theme.toml`).
//!
//! The theme ZIP carries this file to the host, but nothing in the build
//! checked it: a typo'd key, a malformed color or unreadable text would
//! only surface after installation. This module parses the small TOML
//! subset the file uses (sections, bare keys, basic/literal strings,
//! integers, comments) with no new dependency, enforces the exact schema,
//! and checks text contrast the same way [`crate::look`] checks the
//! appearance snapshot it produces.
//!
//! The palette itself is single-sourced in `assets/tokens.json`: every
//! theme color must equal a token role (RGB), with alpha only where the
//! theme is intentionally translucent. [`check_palette_consistency`]
//! encodes that mapping so editing one file without the other fails a test
//! instead of silently drifting.

use serde_json::Value;
use std::collections::BTreeMap;

/// The shipped theme file, exactly as packaged into the theme ZIP.
pub const SHIPPED_THEME: &str = include_str!("../../../packaging/RustDeck/theme.toml");

const SECTIONS: [&str; 3] = ["dark", "light", "appearance"];
const COLOR_SECTIONS: [&str; 2] = ["dark", "light"];
/// The exact color keys both color sections must define.
const COLOR_KEYS: [&str; 17] = [
    "window_bg",
    "sidebar_bg",
    "content_bg",
    "card_bg",
    "address_bar_bg",
    "text",
    "text_secondary",
    "text_tertiary",
    "border",
    "divider",
    "hover",
    "pressed",
    "selection",
    "selection_border",
    "accent",
    "accent_text",
    "danger",
];
const APPEARANCE_KEYS: [&str; 2] = ["backdrop", "menu_material"];
/// Backdrop values the host reports back as `material` in the appearance
/// snapshot; keep in sync with the material set in [`crate::look`].
const BACKDROPS: [&str; 5] = ["mica", "mica_alt", "acrylic", "solid", "glass"];
/// `menu_material` additionally accepts `automatic` (the shipped value,
/// letting the host choose); the host's full enum is not documented in
/// this repository, so the material set above is the accepted remainder.
const MENU_MATERIALS: [&str; 6] = ["automatic", "mica", "mica_alt", "acrylic", "solid", "glass"];
/// Same sane range the appearance snapshot enforces for `text_percent`.
const TEXT_PERCENT_RANGE: std::ops::RangeInclusive<i64> = 75..=125;
/// Surfaces the main text sits on; mirrors the look snapshot check.
const TEXT_BACKGROUNDS: [&str; 5] = [
    "window_bg",
    "sidebar_bg",
    "content_bg",
    "card_bg",
    "address_bar_bg",
];

/// A parsed, schema-valid theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub text_percent: i64,
    /// `dark`/`light` section name -> color key -> `#RRGGBB[AA]` value.
    pub colors: BTreeMap<String, BTreeMap<String, String>>,
    pub backdrop: String,
    pub menu_material: String,
}

impl Theme {
    pub fn color(&self, section: &str, key: &str) -> Option<&str> {
        self.colors.get(section)?.get(key).map(String::as_str)
    }
}

enum Scalar {
    Str(String),
    Int(i64),
}

/// Strip a trailing `#` comment that sits outside any string. The value
/// parsers below consume their string first, so this only ever sees the
/// remainder of a line after a value, or a whole key/section line where a
/// `#` can only start a comment.
fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(i) => line[..i].trim_end(),
        None => line.trim_end(),
    }
}

fn is_bare_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Parse a basic (`"..."`, with the common escapes) or literal (`'...'`)
/// string at the start of `input`, returning the value and the remainder.
fn parse_string(input: &str) -> Result<(String, &str), String> {
    let mut chars = input.char_indices();
    let quote = chars.next().map(|(_, c)| c).unwrap_or_default();
    if quote == '\'' {
        let rest = &input[1..];
        let end = rest.find('\'').ok_or("Theme string is not terminated.")?;
        let value = &rest[..end];
        if value.chars().any(char::is_control) {
            return Err("Theme string contains a control character.".into());
        }
        return Ok((value.to_owned(), &rest[end + 1..]));
    }
    if quote != '"' {
        return Err("Theme value must be a string or an integer.".into());
    }
    let mut value = String::new();
    let mut rest = &input[1..];
    loop {
        let mut it = rest.char_indices();
        let (_, c) = it.next().ok_or("Theme string is not terminated.")?;
        rest = &rest[c.len_utf8()..];
        match c {
            '"' => return Ok((value, rest)),
            '\\' => {
                let mut it = rest.char_indices();
                let (_, esc) = it.next().ok_or("Theme string is not terminated.")?;
                rest = &rest[esc.len_utf8()..];
                value.push(match esc {
                    '"' => '"',
                    '\\' => '\\',
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    _ => return Err(format!("Unsupported escape \\{esc} in theme string.")),
                });
            }
            c if c.is_control() => {
                return Err("Theme string contains a control character.".into());
            }
            c => value.push(c),
        }
    }
}

fn parse_scalar(input: &str) -> Result<Scalar, String> {
    let input = input.trim();
    if input.starts_with('"') || input.starts_with('\'') {
        let (value, rest) = parse_string(input)?;
        if !strip_comment(rest.trim()).is_empty() {
            return Err("Unexpected content after theme string value.".into());
        }
        return Ok(Scalar::Str(value));
    }
    let digits = strip_comment(input);
    // Decimal integers only: no floats, hex, or TOML underscore grouping
    // in this subset, so `100.5` and `1_00` are rejected, not rounded.
    let body = digits.strip_prefix(['+', '-']).unwrap_or(digits);
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "Theme value {digits:?} must be a string or an integer."
        ));
    }
    digits
        .parse::<i64>()
        .map(Scalar::Int)
        .map_err(|_| format!("Theme integer {digits:?} is out of range."))
}

/// Parse the TOML subset into `section -> key -> scalar`, with the root
/// table under the empty section name. Duplicate sections and keys are
/// rejected, as TOML requires.
fn parse_toml(source: &str) -> Result<BTreeMap<String, BTreeMap<String, Scalar>>, String> {
    let mut tables: BTreeMap<String, BTreeMap<String, Scalar>> = BTreeMap::new();
    let mut current = String::new();
    tables.insert(current.clone(), BTreeMap::new());
    for (index, raw) in source.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let header = strip_comment(rest);
            let name = header
                .strip_suffix(']')
                .map(str::trim)
                .filter(|name| is_bare_key(name))
                .ok_or_else(|| format!("Theme line {line_no}: malformed section header."))?;
            if tables.contains_key(name) {
                return Err(format!("Theme line {line_no}: duplicate section [{name}]."));
            }
            current = name.to_owned();
            tables.insert(current.clone(), BTreeMap::new());
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("Theme line {line_no}: expected `key = value`."))?;
        let key = key.trim();
        if !is_bare_key(key) {
            return Err(format!("Theme line {line_no}: invalid key {key:?}."));
        }
        let scalar = parse_scalar(value).map_err(|e| format!("Theme line {line_no}: {e}"))?;
        let table = tables.get_mut(&current).expect("current section exists");
        if table.insert(key.to_owned(), scalar).is_some() {
            return Err(format!(
                "Theme line {line_no}: duplicate key {key} in section [{current}]."
            ));
        }
    }
    Ok(tables)
}

fn exact_keys(
    table: &BTreeMap<String, Scalar>,
    expected: &[&str],
    what: &str,
) -> Result<(), String> {
    let actual: Vec<&str> = table.keys().map(String::as_str).collect();
    let mut expected: Vec<&str> = expected.to_vec();
    expected.sort_unstable();
    if actual != expected {
        return Err(format!(
            "Theme {what} must have exactly the keys {expected:?}, got {actual:?}."
        ));
    }
    Ok(())
}

fn string_value<'a>(
    table: &'a BTreeMap<String, Scalar>,
    key: &str,
    what: &str,
) -> Result<&'a str, String> {
    match table.get(key) {
        Some(Scalar::Str(value)) => Ok(value),
        _ => Err(format!("Theme {what}.{key} must be a string.")),
    }
}

fn is_hex_color(value: &str) -> bool {
    matches!(value.len(), 7 | 9)
        && value.starts_with('#')
        && value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

/// Parse and validate a theme document: exact sections and keys,
/// `#RRGGBB`/`#RRGGBBAA` colors, a sane `text_percent`, known appearance
/// enum values, and at least 3.0:1 contrast for the main text on every
/// surface it sits on and for accent text on the accent color (the same
/// semantic floor as the look snapshot; alpha-last foregrounds are
/// composited over their background, background alpha is ignored because
/// the backdrop behind a translucent surface is unknown here).
pub fn validate_theme(source: &str) -> Result<Theme, String> {
    let tables = parse_toml(source)?;

    let root = &tables[""];
    exact_keys(root, &["text_percent"], "root")?;
    let text_percent = match root.get("text_percent") {
        Some(Scalar::Int(n)) if TEXT_PERCENT_RANGE.contains(n) => *n,
        Some(Scalar::Int(n)) => {
            return Err(format!(
                "Theme text_percent {n} is outside {}..={}.",
                TEXT_PERCENT_RANGE.start(),
                TEXT_PERCENT_RANGE.end()
            ));
        }
        _ => return Err("Theme text_percent must be an integer.".into()),
    };

    let sections: Vec<&str> = tables
        .keys()
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .collect();
    let mut expected_sections = SECTIONS.to_vec();
    expected_sections.sort_unstable();
    if sections != expected_sections {
        return Err(format!(
            "Theme must have exactly the sections {expected_sections:?}, got {sections:?}."
        ));
    }

    let mut colors = BTreeMap::new();
    for section in COLOR_SECTIONS {
        let table = &tables[section];
        exact_keys(table, &COLOR_KEYS, &format!("[{section}]"))?;
        let mut section_colors = BTreeMap::new();
        for key in COLOR_KEYS {
            let value = string_value(table, key, section)?;
            if !is_hex_color(value) {
                return Err(format!(
                    "Theme {section}.{key} must be a #RRGGBB or #RRGGBBAA hex color, got {value:?}."
                ));
            }
            section_colors.insert(key.to_owned(), value.to_owned());
        }
        let text = &section_colors["text"];
        for background in TEXT_BACKGROUNDS {
            if crate::contrast_ratio(text, &section_colors[background]).is_none_or(|r| r < 3.0) {
                return Err(format!(
                    "Theme {section}.text contrast against {section}.{background} is below 3.0."
                ));
            }
        }
        if crate::contrast_ratio(&section_colors["accent_text"], &section_colors["accent"])
            .is_none_or(|r| r < 3.0)
        {
            return Err(format!(
                "Theme {section}.accent_text contrast against {section}.accent is below 3.0."
            ));
        }
        colors.insert(section.to_owned(), section_colors);
    }

    let appearance = &tables["appearance"];
    exact_keys(appearance, &APPEARANCE_KEYS, "[appearance]")?;
    let backdrop = string_value(appearance, "backdrop", "appearance")?;
    if !BACKDROPS.contains(&backdrop) {
        return Err(format!(
            "Theme appearance.backdrop must be one of {BACKDROPS:?}, got {backdrop:?}."
        ));
    }
    let menu_material = string_value(appearance, "menu_material", "appearance")?;
    if !MENU_MATERIALS.contains(&menu_material) {
        return Err(format!(
            "Theme appearance.menu_material must be one of {MENU_MATERIALS:?}, got {menu_material:?}."
        ));
    }

    Ok(Theme {
        text_percent,
        colors,
        backdrop: backdrop.to_owned(),
        menu_material: menu_material.to_owned(),
    })
}

/// How a theme color's alpha may differ from its (opaque) token role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alpha {
    /// No alpha suffix: the theme value is the token value verbatim.
    Opaque,
    /// Intentionally translucent surface; the exact alpha byte per
    /// section is pinned here because tokens carry no alpha to derive
    /// it from, so an alpha tweak is a deliberate, reviewed change.
    Pinned {
        dark: &'static str,
        light: &'static str,
    },
}

/// Theme color key -> design-token role, for both `dark` and `light`.
/// Intentional differences from a same-name mapping are encoded here:
/// surfaces take frame/pane/group/field, text takes ink/muted/quiet,
/// `border` is the stronger `controlEdge` (not `line`, which is the
/// divider), `selection_border` reuses `accent`, and `danger` is `error`.
/// Token roles with no theme counterpart (`overlay`, `accentHover`,
/// `accentDown`, `focus`, `ok`, `warning`) are host-internal and absent.
const PALETTE_MAP: [(&str, &str, Alpha); 17] = [
    (
        "window_bg",
        "frame",
        Alpha::Pinned {
            dark: "AB",
            light: "BD",
        },
    ),
    (
        "sidebar_bg",
        "frame",
        Alpha::Pinned {
            dark: "38",
            light: "2B",
        },
    ),
    (
        "content_bg",
        "pane",
        Alpha::Pinned {
            dark: "EE",
            light: "F0",
        },
    ),
    ("card_bg", "group", Alpha::Opaque),
    ("address_bar_bg", "field", Alpha::Opaque),
    ("text", "ink", Alpha::Opaque),
    ("text_secondary", "muted", Alpha::Opaque),
    ("text_tertiary", "quiet", Alpha::Opaque),
    ("border", "controlEdge", Alpha::Opaque),
    ("divider", "line", Alpha::Opaque),
    ("hover", "hover", Alpha::Opaque),
    ("pressed", "pressed", Alpha::Opaque),
    ("selection", "selected", Alpha::Opaque),
    ("selection_border", "accent", Alpha::Opaque),
    ("accent", "accent", Alpha::Opaque),
    ("accent_text", "onAccent", Alpha::Opaque),
    ("danger", "error", Alpha::Opaque),
];

/// Fail if any theme color drifts from the design-token role it maps to
/// in [`PALETTE_MAP`] (RGB equality, case-insensitive, plus the pinned
/// alpha rule). This is what makes `assets/tokens.json` the single
/// palette source: recoloring a role there without updating the theme
/// (or vice versa) is a test failure, not a silent mismatch in the ZIP.
pub fn check_palette_consistency(theme: &Theme, tokens: &Value) -> Result<(), String> {
    for section in COLOR_SECTIONS {
        for (key, role, alpha) in PALETTE_MAP {
            let actual = theme
                .color(section, key)
                .ok_or_else(|| format!("Theme {section}.{key} is missing."))?;
            let token = tokens[section][role]
                .as_str()
                .ok_or_else(|| format!("Design tokens {section}.{role} is missing."))?;
            let expected = match alpha {
                Alpha::Opaque => token.to_owned(),
                Alpha::Pinned { dark, light } => {
                    format!("{token}{}", if section == "dark" { dark } else { light })
                }
            };
            if !actual.eq_ignore_ascii_case(&expected) {
                return Err(format!(
                    "Theme {section}.{key} is {actual}, but design token {section}.{role} \
                     requires {expected}; update both files together."
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> Theme {
        validate_theme(SHIPPED_THEME).unwrap()
    }

    #[test]
    fn shipped_theme_is_valid() {
        let theme = shipped();
        assert_eq!(theme.text_percent, 100);
        assert_eq!(theme.backdrop, "glass");
        assert_eq!(theme.menu_material, "automatic");
        assert_eq!(theme.color("dark", "accent"), Some("#FF8850"));
        assert_eq!(theme.color("light", "window_bg"), Some("#F1F2F4BD"));
    }

    #[test]
    fn shipped_theme_matches_tokens() {
        let tokens = crate::tokens().unwrap();
        check_palette_consistency(&shipped(), &tokens).unwrap();
    }

    #[test]
    fn palette_drift_is_detected() {
        let tokens = crate::tokens().unwrap();
        // One hex digit changed in the theme only.
        let drifted = SHIPPED_THEME.replace("#FF8850", "#FF8851");
        let theme = validate_theme(&drifted).unwrap();
        let err = check_palette_consistency(&theme, &tokens).unwrap_err();
        assert!(err.contains("dark.selection_border"), "{err}");
        // A token recolored without updating the theme.
        let mut tokens = tokens;
        tokens["light"]["ink"] = Value::String("#1B1D22".into());
        let err = check_palette_consistency(&shipped(), &tokens).unwrap_err();
        assert!(err.contains("light.text"), "{err}");
        // Alpha drift on a translucent surface, and alpha appearing on
        // a color that must stay opaque.
        for drifted in [
            SHIPPED_THEME.replace("#161719AB", "#161719AC"),
            SHIPPED_THEME.replace("#161719AB", "#161719"),
            SHIPPED_THEME.replace("card_bg = \"#242629\"", "card_bg = \"#242629FF\""),
        ] {
            let theme = validate_theme(&drifted).unwrap();
            assert!(
                check_palette_consistency(&theme, &crate::tokens().unwrap()).is_err(),
                "{drifted}"
            );
        }
    }

    #[test]
    fn invalid_theme_fixtures_are_rejected() {
        let cases: Vec<String> = vec![
            // Unknown / missing / duplicated schema entries.
            SHIPPED_THEME.replace(
                "danger = \"#FF9793\"",
                "danger = \"#FF9793\"\nglow = \"#FFFFFF\"",
            ),
            SHIPPED_THEME.replace("danger = \"#FF9793\"\n", ""),
            SHIPPED_THEME.replace("[light]", "[black]"),
            SHIPPED_THEME.replace("[appearance]", "[appearance]\n[appearance]"),
            format!("{SHIPPED_THEME}\n[extra]\nkey = 1\n"),
            SHIPPED_THEME.replace(
                "text_percent = 100",
                "text_percent = 100\ntext_percent = 100",
            ),
            SHIPPED_THEME.replace("text_percent = 100\n", ""),
            // text_percent must be an integer in the sane range.
            SHIPPED_THEME.replace("text_percent = 100", "text_percent = 0"),
            SHIPPED_THEME.replace("text_percent = 100", "text_percent = 200"),
            SHIPPED_THEME.replace("text_percent = 100", "text_percent = 100.5"),
            SHIPPED_THEME.replace("text_percent = 100", "text_percent = \"100\""),
            // Malformed colors.
            SHIPPED_THEME.replace("\"#FF8850\"", "\"#FF885\""),
            SHIPPED_THEME.replace("\"#FF8850\"", "\"#GG8850\""),
            SHIPPED_THEME.replace("\"#FF8850\"", "\"FF8850\""),
            SHIPPED_THEME.replace("accent = \"#FF8850\"", "accent = 16742224"),
            // Unknown appearance enum values.
            SHIPPED_THEME.replace("backdrop = \"glass\"", "backdrop = \"neon\""),
            SHIPPED_THEME.replace("menu_material = \"automatic\"", "menu_material = \"neon\""),
            SHIPPED_THEME.replace("backdrop = \"glass\"", "backdrop = \"automatic\""),
            // Unreadable text: matching a background, fully transparent,
            // and accent text matching the accent.
            SHIPPED_THEME.replace("text = \"#F5F6F7\"", "text = \"#161719\""),
            SHIPPED_THEME.replace("text = \"#F5F6F7\"", "text = \"#F5F6F700\""),
            SHIPPED_THEME.replace("accent_text = \"#21160F\"", "accent_text = \"#FF8850\""),
            // Malformed TOML subset lines.
            SHIPPED_THEME.replace("backdrop = \"glass\"", "backdrop \"glass\""),
            SHIPPED_THEME.replace("backdrop = \"glass\"", "backdrop = \"glass"),
            SHIPPED_THEME.replace("backdrop = \"glass\"", "backdrop = \"glass\" trailing"),
            SHIPPED_THEME.replace("[dark]", "[dark"),
            String::new(),
        ];
        for case in &cases {
            assert!(validate_theme(case).is_err(), "accepted: {case}");
        }
    }

    #[test]
    fn valid_variants_are_accepted() {
        for variant in [
            SHIPPED_THEME.replace("text_percent = 100", "text_percent = 75"),
            SHIPPED_THEME.replace("text_percent = 100", "text_percent = 125"),
            SHIPPED_THEME.replace("backdrop = \"glass\"", "backdrop = \"solid\" # opaque"),
            SHIPPED_THEME.replace("menu_material = \"automatic\"", "menu_material = 'mica'"),
            // Explicit opaque alpha on text keeps full contrast.
            SHIPPED_THEME.replace("text = \"#F5F6F7\"", "text = \"#F5F6F7FF\""),
        ] {
            assert!(validate_theme(&variant).is_ok(), "rejected: {variant}");
        }
    }
}
