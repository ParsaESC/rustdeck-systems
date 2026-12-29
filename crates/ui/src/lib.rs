use serde_json::Value;
use std::collections::BTreeSet;

pub const TOKENS: &str = include_str!("../../../assets/tokens.json");
pub mod look;
pub mod theme;

const TOP_LEVEL: [&str; 7] = [
    "light", "dark", "black", "space", "radius", "timingMs", "geometry",
];
const THEME_SETS: [&str; 3] = ["light", "dark", "black"];
/// The exact color roles every theme set must define, so light, dark and
/// black always carry the identical key set.
const THEME_KEYS: [&str; 21] = [
    "frame",
    "pane",
    "group",
    "field",
    "overlay",
    "line",
    "controlEdge",
    "ink",
    "muted",
    "quiet",
    "hover",
    "pressed",
    "selected",
    "accent",
    "onAccent",
    "accentHover",
    "accentDown",
    "focus",
    "ok",
    "warning",
    "error",
];
const RADIUS_KEYS: [&str; 4] = ["input", "group", "overlay", "toggle"];
const TIMING_KEYS: [&str; 5] = ["quick", "standard", "reveal", "submenu", "leave"];
const GEOMETRY_KEYS: [&str; 7] = [
    "caption",
    "toolbar",
    "sidebar",
    "rail",
    "row",
    "status",
    "inspector",
];

/// Parse an `#RRGGBB` or `#RRGGBBAA` (alpha last) hex color into sRGB
/// channels in `0.0..=255.0` plus alpha in `0.0..=1.0`.
fn parse_hex(color: &str) -> Option<([f64; 3], f64)> {
    let hex = color.strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(f64::from);
    let rgb = [channel(0)?, channel(2)?, channel(4)?];
    let alpha = if hex.len() == 8 {
        channel(6)? / 255.0
    } else {
        1.0
    };
    Some((rgb, alpha))
}

/// WCAG 2.x relative luminance of an sRGB color with channels in
/// `0.0..=255.0`.
fn luminance(rgb: [f64; 3]) -> f64 {
    let linear = |channel: f64| {
        let c = channel / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
}

/// WCAG contrast ratio between a foreground and a background hex color.
///
/// Alpha choice: a 9-char `#RRGGBBAA` foreground is composited over the
/// background in sRGB space (as a renderer would), so fully transparent
/// text has ratio 1.0 and is rejected rather than passing on its RGB
/// alone. The background's own alpha is ignored and it is treated as
/// opaque, because the backdrop behind it is unknown here. Design tokens
/// are `#RRGGBB` only, so this only matters for appearance snapshots.
pub(crate) fn contrast_ratio(foreground: &str, background: &str) -> Option<f64> {
    let (fg, alpha) = parse_hex(foreground)?;
    let (bg, _) = parse_hex(background)?;
    let composited = [
        alpha * fg[0] + (1.0 - alpha) * bg[0],
        alpha * fg[1] + (1.0 - alpha) * bg[1],
        alpha * fg[2] + (1.0 - alpha) * bg[2],
    ];
    let (fg_lum, bg_lum) = (luminance(composited), luminance(bg));
    let (lighter, darker) = if fg_lum >= bg_lum {
        (fg_lum, bg_lum)
    } else {
        (bg_lum, fg_lum)
    };
    Some((lighter + 0.05) / (darker + 0.05))
}

fn exact_keys(
    object: &serde_json::Map<String, Value>,
    expected: &[&str],
    what: &str,
) -> Result<(), String> {
    let actual: BTreeSet<&str> = object.keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = expected.iter().copied().collect();
    if actual != expected {
        return Err(format!(
            "Design tokens {what} must have exactly the keys {expected:?}, got {actual:?}."
        ));
    }
    Ok(())
}

fn positive_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite() && *n > 0.0)
}

fn validate_number_group(value: &Value, keys: &[&str], what: &str) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Design tokens {what} must be an object."))?;
    exact_keys(object, keys, what)?;
    for key in keys {
        if positive_number(&object[*key]).is_none() {
            return Err(format!(
                "Design tokens {what}.{key} must be a positive number."
            ));
        }
    }
    Ok(())
}

/// Validate a parsed design-token document against the shipped schema:
/// only the known top-level sections, light/dark/black theme sets with the
/// identical exact key set of `#RRGGBB` colors whose ink keeps at least
/// 4.5:1 contrast on frame/pane/group, a strictly ascending positive
/// spacing scale, and positive radius/timingMs/geometry numbers under
/// their expected keys.
pub fn validate_tokens(value: &Value) -> Result<(), String> {
    let root = value
        .as_object()
        .ok_or("Design tokens must be a JSON object.")?;
    exact_keys(root, &TOP_LEVEL, "top level")?;

    for theme in THEME_SETS {
        let set = root[theme]
            .as_object()
            .ok_or_else(|| format!("Design tokens {theme} must be an object."))?;
        exact_keys(set, &THEME_KEYS, theme)?;
        for key in THEME_KEYS {
            let color = set[key].as_str().filter(|s| {
                s.len() == 7
                    && s.starts_with('#')
                    && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
            });
            if color.is_none() {
                return Err(format!(
                    "Design tokens {theme}.{key} must be a #RRGGBB hex color."
                ));
            }
        }
        let ink = set["ink"].as_str().unwrap_or_default();
        for background in ["frame", "pane", "group"] {
            let ratio = contrast_ratio(ink, set[background].as_str().unwrap_or_default());
            if ratio.is_none_or(|r| r < 4.5) {
                return Err(format!(
                    "Design tokens {theme}.ink contrast against {theme}.{background} is below 4.5."
                ));
            }
        }
    }

    let space = root["space"]
        .as_array()
        .filter(|values| !values.is_empty())
        .ok_or("Design tokens space must be a non-empty array.")?;
    let mut previous = 0.0;
    for value in space {
        let step = positive_number(value)
            .ok_or("Design tokens space must contain only positive numbers.")?;
        if step <= previous {
            return Err("Design tokens space must be strictly ascending.".into());
        }
        previous = step;
    }

    validate_number_group(&root["radius"], &RADIUS_KEYS, "radius")?;
    validate_number_group(&root["timingMs"], &TIMING_KEYS, "timingMs")?;
    validate_number_group(&root["geometry"], &GEOMETRY_KEYS, "geometry")?;
    Ok(())
}

/// The shipped design tokens, parsed and schema-validated.
pub fn tokens() -> Result<Value, String> {
    let value: Value =
        serde_json::from_str(TOKENS).map_err(|e| format!("Invalid design tokens: {e}"))?;
    validate_tokens(&value)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shipped() -> Value {
        serde_json::from_str(TOKENS).unwrap()
    }

    #[test]
    fn shipped_tokens_are_valid() {
        let tokens = tokens().unwrap();
        for theme in THEME_SETS {
            assert!(tokens[theme].is_object(), "{theme}");
        }
        assert_eq!(tokens["black"]["frame"], "#000000");
        assert!(validate_tokens(&shipped()).is_ok());
    }

    #[test]
    fn missing_black_or_unknown_keys_are_rejected() {
        let mut v = shipped();
        v.as_object_mut().unwrap().remove("black");
        assert!(validate_tokens(&v).is_err());

        let mut v = shipped();
        v["extra"] = json!({});
        assert!(validate_tokens(&v).is_err());

        // A theme set that drifts from the shared key set is rejected.
        let mut v = shipped();
        v["dark"].as_object_mut().unwrap().remove("hover");
        assert!(validate_tokens(&v).is_err());
        let mut v = shipped();
        v["light"]["glow"] = json!("#FFFFFF");
        assert!(validate_tokens(&v).is_err());
    }

    #[test]
    fn invalid_hex_and_low_ink_contrast_are_rejected() {
        for bad in ["red", "#12345", "#F5F6F7FF", "#GGGGGG", "F5F6F7"] {
            let mut v = shipped();
            v["dark"]["ink"] = json!(bad);
            assert!(validate_tokens(&v).is_err(), "{bad}");
        }
        // Ink equal to a background, and ink merely close to it, both fail.
        let mut v = shipped();
        v["light"]["ink"] = v["light"]["frame"].clone();
        assert!(validate_tokens(&v).is_err());
        let mut v = shipped();
        v["black"]["ink"] = json!("#3A3D42");
        assert!(validate_tokens(&v).is_err());
    }

    #[test]
    fn malformed_scales_are_rejected() {
        for (pointer, value) in [
            ("/space", json!([2, 4, 4, 8])),
            ("/space", json!([8, 4])),
            ("/space", json!([0, 4])),
            ("/space", json!([])),
            ("/radius/input", json!(0)),
            ("/radius/input", json!(-6)),
            ("/timingMs/quick", json!("120")),
            ("/geometry/sidebar", Value::Null),
        ] {
            let mut v = shipped();
            *v.pointer_mut(pointer).unwrap() = value;
            assert!(validate_tokens(&v).is_err(), "{pointer}");
        }
        let mut v = shipped();
        v["radius"].as_object_mut().unwrap().remove("toggle");
        assert!(validate_tokens(&v).is_err());
        let mut v = shipped();
        v["geometry"]["gutter"] = json!(16);
        assert!(validate_tokens(&v).is_err());
    }
}
