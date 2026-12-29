//! RustyFiles v1 appearance bridge. The host owns the snapshot. We only read the
//! advertised file, never private settings or assets referenced by untrusted text.
use serde_json::{Value, json};
use std::{
    env,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_SNAPSHOT: u64 = 256 * 1024;
const THEMES: [&str; 4] = ["light", "dark", "black", "system"];
const COLORS: [&str; 15] = [
    "window",
    "sidebar",
    "content",
    "card",
    "text",
    "text_secondary",
    "text_tertiary",
    "border",
    "divider",
    "accent",
    "accent_text",
    "hover",
    "pressed",
    "selection",
    "danger",
];
const GLASS: [&str; 5] = ["frost", "tint", "refraction", "saturation", "surface"];

fn installed_path(exe: &Path) -> Option<PathBuf> {
    let version = exe.parent()?;
    let addon = version.parent()?;
    if !exe.file_name()?.eq_ignore_ascii_case("rustdeck.exe")
        || !addon.file_name()?.eq_ignore_ascii_case("rustdeck")
    {
        return None;
    }
    let folder = version.file_name()?.to_str()?;
    let numeric = folder.trim_start_matches('v').split(['+', '-']).next()?;
    if numeric.split('.').count() != 3 || !numeric.split('.').all(|n| n.parse::<u32>().is_ok()) {
        return None;
    }
    Some(addon.parent()?.join("look.json"))
}

pub fn path() -> Option<PathBuf> {
    env::var_os("RUSTYFILES_LOOK")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| installed_path(&env::current_exe().ok()?))
}

fn arg(name: &str, args: impl Iterator<Item = String>) -> Option<String> {
    let mut args = args;
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
        if let Some(value) = a.strip_prefix(name).and_then(|s| s.strip_prefix('=')) {
            return Some(value.to_owned());
        }
    }
    None
}

fn preference(name: &str) -> String {
    let value = arg(
        name,
        env::args_os().skip(1).filter_map(|s| s.into_string().ok()),
    )
    .unwrap_or_default()
    .to_ascii_lowercase();
    match name {
        "--theme" if THEMES.contains(&value.as_str()) => value,
        "--lang" if value != "system" => lang(&value).unwrap_or("system").into(),
        _ => "system".into(),
    }
}

pub fn theme() -> String {
    preference("--theme")
}
pub fn language() -> String {
    preference("--lang")
}

fn lang(code: &str) -> Option<&'static str> {
    if code.len() > 40
        || !code
            .split(['-', '_'])
            .all(|word| !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        return None;
    }
    let first = code.split(['-', '_']).next()?;
    if !first.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(if first.eq_ignore_ascii_case("fa") {
        "fa"
    } else {
        "en"
    })
}

fn color(v: &Value) -> Result<&str, String> {
    v.as_str()
        .filter(|s| {
            matches!(s.len(), 7 | 9)
                && s.starts_with('#')
                && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        })
        .ok_or_else(|| "Invalid appearance color.".into())
}
fn snapshot(v: Value) -> Result<Value, String> {
    if v["version"].as_u64() != Some(1) {
        return Err("Unsupported appearance version.".into());
    }
    let theme = v["theme"]
        .as_str()
        .filter(|s| THEMES[..3].contains(s))
        .ok_or("Unknown resolved theme.")?;
    let setting = v["theme_setting"]
        .as_str()
        .filter(|s| THEMES.contains(s))
        .ok_or("Invalid theme preference.")?;
    let language = v["language"]
        .as_str()
        .and_then(lang)
        .ok_or("Invalid language.")?;
    let font = v["font"]
        .as_str()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 256
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '/' | '\\' | '#' | ':' | ','))
        })
        .ok_or("Expected a font family name. / نام یک خانوادهٔ قلم انتظار می‌رود.")?;
    let percent = v["text_percent"]
        .as_u64()
        .filter(|n| (75..=125).contains(n))
        .ok_or("Invalid appearance scale.")?;
    let mut material = v["material"]
        .as_str()
        .filter(|s| matches!(*s, "mica" | "mica_alt" | "acrylic" | "solid" | "glass"))
        .ok_or("Invalid backdrop.")?;
    if theme == "black" {
        material = "solid"
    }
    let mut glass = Value::Null;
    if material == "glass" {
        for field in GLASS {
            glass[field] = v["glass"][field]
                .as_u64()
                .filter(|n| *n <= 100)
                .ok_or("Invalid glass setting.")?
                .into();
        }
    }
    let mut colors = json!({});
    for field in COLORS {
        colors[field] = color(&v["colors"][field])?.into();
    }
    let accent = color(&v["accent"])?;
    if !accent.eq_ignore_ascii_case(color(&colors["accent"])?) {
        return Err("Inconsistent appearance accent.".into());
    }
    // Semantic check: syntactically valid colors can still render text
    // invisible. Require at least 3.0:1 WCAG contrast for the main text on
    // every surface it sits on, and for text drawn on the accent color.
    // Alpha-last colors are composited over their background; see
    // `crate::contrast_ratio` for the exact choice.
    let text = color(&colors["text"])?;
    for background in ["window", "content", "card", "sidebar"] {
        if crate::contrast_ratio(text, color(&colors[background])?).is_none_or(|r| r < 3.0) {
            return Err(format!(
                "Appearance text contrast against {background} is below 3.0. / \
                 کنتراست متن ظاهر در برابر پس‌زمینه‌اش کمتر از ۳٫۰ است."
            ));
        }
    }
    if crate::contrast_ratio(color(&colors["accent_text"])?, accent).is_none_or(|r| r < 3.0) {
        return Err(
            "Appearance accent text contrast against the accent color is below 3.0. / \
             کنتراست متن روی رنگ تأکید کمتر از ۳٫۰ است."
                .into(),
        );
    }
    Ok(json!({
        "version":1,"theme":theme,"theme_setting":setting,"language":language,"accent":accent,
        "font":font,"text_percent":percent,"material":material,"glass":glass,"colors":colors
    }))
}

/// Reopen by name after replacement. A failed parse must leave the caller's last
/// valid snapshot intact. Unknown v1 extensions are dropped from the returned object.
pub fn load(path: &Path) -> Result<Value, String> {
    // Stat before opening: opening a FIFO (or another non-regular file)
    // can block indefinitely, so reject it from metadata alone. The size
    // cap is also enforced here, before any bytes are read.
    let metadata = std::fs::metadata(path).map_err(|_| "Appearance file unavailable.")?;
    if !metadata.is_file() {
        return Err("Expected an appearance file.".into());
    }
    if metadata.len() > MAX_SNAPSHOT {
        return Err("Appearance file is too large.".into());
    }
    let file = File::open(path).map_err(|_| "Appearance file unavailable.")?;
    // Recheck on the opened handle in case the path was swapped between
    // the stat and the open; the capped read below bounds the rest.
    let metadata = file
        .metadata()
        .map_err(|_| "Appearance file unavailable.")?;
    if !metadata.is_file() {
        return Err("Expected an appearance file.".into());
    }
    if metadata.len() > MAX_SNAPSHOT {
        return Err("Appearance file is too large.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SNAPSHOT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the appearance file.")?;
    if bytes.len() as u64 > MAX_SNAPSHOT {
        return Err("Appearance file is too large.".into());
    }
    snapshot(serde_json::from_slice(&bytes).map_err(|_| "Incomplete appearance file.")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Value {
        // Realistic dark palette (mirroring the dark design tokens) so the
        // semantic contrast checks pass; hover keeps an alpha-last value.
        json!({"version":1,"theme":"dark","theme_setting":"system","language":"fa-IR",
            "accent":"#FF8850","font":"Segoe UI Variable","text_percent":112,"material":"glass",
            "glass":{"frost":0,"tint":100,"saturation":40,"refraction":80,"surface":50},
            "colors":{"window":"#161719","sidebar":"#1E2023","content":"#1E2023","card":"#242629",
                "text":"#F5F6F7","text_secondary":"#B4BAC3","text_tertiary":"#A2A9B2",
                "border":"#393C41","divider":"#393C41","accent":"#FF8850","accent_text":"#21160F",
                "hover":"#303338AE","pressed":"#383C42","selection":"#34373C","danger":"#FF9793",
                "extension":"ignored"},"extension":42})
    }

    #[test]
    fn only_uses_install_layout_for_direct_launch() {
        assert_eq!(
            installed_path(Path::new("root/rustdeck/0.1.0/rustdeck.exe")),
            Some(PathBuf::from("root/look.json"))
        );
        assert!(installed_path(Path::new("root/other/0.1.0/rustdeck.exe")).is_none());
        assert!(installed_path(Path::new("root/rustdeck/debug/rustdeck.exe")).is_none());
        assert_eq!(
            arg(
                "--lang",
                ["--ignored", "--lang=fa"].map(String::from).into_iter()
            )
            .as_deref(),
            Some("fa")
        );
        assert_eq!(
            arg(
                "--theme",
                ["--theme", "light"].map(String::from).into_iter()
            )
            .as_deref(),
            Some("light")
        );
    }
    #[test]
    fn preserves_alpha_last_and_handles_fallbacks() {
        let mut v = snapshot(sample()).unwrap();
        assert_eq!(v["colors"]["hover"], "#303338AE");
        assert_eq!(v["language"], "fa");
        assert!(v.get("extension").is_none());
        assert!(v["colors"].get("extension").is_none());
        v["theme"] = json!("black");
        v["language"] = json!("fr-FR");
        let v = snapshot(v).unwrap();
        assert_eq!(v["material"], "solid");
        assert_eq!(v["language"], "en");
        assert!(v["glass"].is_null());
    }
    #[test]
    fn rejects_partial_or_invalid_values() {
        for (pointer, value) in [
            ("/version", json!(2)),
            ("/font", json!("file:///local.ttf")),
            ("/glass/tint", json!(101)),
            ("/colors/hover", json!("#12345g")),
            ("/text_percent", json!(0)),
            ("/colors/text", Value::Null),
        ] {
            let mut v = sample();
            *v.pointer_mut(pointer).unwrap() = value;
            assert!(snapshot(v).is_err());
        }
    }
    #[test]
    fn valid_realistic_sample_passes() {
        assert!(snapshot(sample()).is_ok());
    }
    #[test]
    fn sample_palette_matches_dark_tokens() {
        // The sample mirrors the dark design tokens; pin that mapping so
        // a palette change in tokens.json cannot leave this fixture (and
        // the contrast checks built on it) testing stale colors.
        let tokens = crate::tokens().unwrap();
        let dark = &tokens["dark"];
        let colors = &sample()["colors"];
        for (field, role) in [
            ("window", "frame"),
            ("sidebar", "pane"),
            ("content", "pane"),
            ("card", "group"),
            ("text", "ink"),
            ("text_secondary", "muted"),
            ("text_tertiary", "quiet"),
            ("border", "line"),
            ("divider", "line"),
            ("accent", "accent"),
            ("accent_text", "onAccent"),
            ("pressed", "pressed"),
            ("selection", "selected"),
            ("danger", "error"),
        ] {
            assert_eq!(colors[field], dark[role], "{field} vs dark.{role}");
        }
        // Hover keeps an alpha-last value; its RGB is the hover token.
        let hover = colors["hover"].as_str().unwrap();
        assert_eq!(&hover[..7], dark["hover"].as_str().unwrap());
        assert_eq!(sample()["accent"], dark["accent"]);
    }
    #[test]
    fn empty_or_whitespace_font_is_rejected() {
        for font in ["", "   ", "\t \n"] {
            let mut v = sample();
            v["font"] = json!(font);
            let err = snapshot(v).unwrap_err();
            // Semantic failures are reported bilingually.
            assert!(err.contains("font"), "{err}");
            assert!(err.contains("قلم"), "{err}");
        }
    }
    #[test]
    fn text_matching_a_background_is_rejected() {
        for background in ["window", "content", "card", "sidebar"] {
            let mut v = sample();
            v["colors"]["text"] = v["colors"][background].clone();
            let err = snapshot(v).unwrap_err();
            assert!(err.contains("contrast"), "{background}: {err}");
            assert!(err.contains("کنتراست"), "{background}: {err}");
        }
    }
    #[test]
    fn low_contrast_text_and_accent_text_are_rejected() {
        // Close to the dark surfaces but not identical to any of them.
        let mut v = sample();
        v["colors"]["text"] = json!("#2A2D31");
        assert!(snapshot(v).is_err());
        // Fully transparent text composites to the background: ratio 1.0.
        let mut v = sample();
        v["colors"]["text"] = json!("#F5F6F700");
        assert!(snapshot(v).is_err());
        // Accent text matching, or nearly matching, the accent color.
        for accent_text in ["#FF8850", "#F47840"] {
            let mut v = sample();
            v["colors"]["accent_text"] = json!(accent_text);
            let err = snapshot(v).unwrap_err();
            assert!(err.contains("accent"), "{err}");
            assert!(err.contains("کنتراست"), "{err}");
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("rustdeck-ui-look-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn load_rejects_oversized_file_and_directory() {
        let dir = temp_dir("oversized");
        let big = dir.join("look.json");
        std::fs::write(&big, vec![b' '; (MAX_SNAPSHOT + 1) as usize]).unwrap();
        let err = load(&big).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        // A directory is not a regular file and is rejected from metadata.
        let err = load(&dir).unwrap_err();
        assert!(err.contains("appearance file"), "{err}");
        // A valid snapshot file still loads.
        let good = dir.join("good.json");
        std::fs::write(&good, serde_json::to_vec(&sample()).unwrap()).unwrap();
        assert_eq!(load(&good).unwrap()["theme"], "dark");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[cfg(unix)]
    #[test]
    fn load_rejects_fifo_without_opening_it() {
        let dir = temp_dir("fifo");
        let fifo = dir.join("look.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success());
        if made {
            // Stat-before-open: this returns instead of blocking on open.
            let err = load(&fifo).unwrap_err();
            assert!(err.contains("appearance file"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
