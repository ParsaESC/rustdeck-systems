// Pure catalog validation shared by `build.rs` and the unit tests.
//
// `build.rs` includes this file directly and `src/lib.rs` includes it as a
// `#[cfg(test)]` module, so the exact checks that gate the build also run
// against invalid fixtures under `cargo test -p catalog`. Nothing here reads
// the filesystem; callers pass already-split table rows. (Plain comments, not
// `//!`: inner doc comments do not survive `include!`.)

use std::collections::{BTreeMap, BTreeSet};

const KINDS: [&str; 5] = ["nav", "direct", "info", "link", "manual"];
/// Windows 10 RTM; anything lower is not a plausible `min_build`.
const MIN_WINDOWS_BUILD: u32 = 10240;
const MAX_WINDOWS_BUILD: u32 = 99999;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CatalogRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) category: &'a str,
    pub(crate) route: &'a str,
    pub(crate) suffix: &'a str,
    pub(crate) hardware: &'a str,
    pub(crate) min_build: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RequirementRow<'a> {
    pub(crate) code: &'a str,
    pub(crate) en: &'a str,
    pub(crate) fa: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LocaleRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) title: &'a str,
    pub(crate) alias: &'a str,
    pub(crate) breadcrumb: &'a str,
}

/// Ids look like `home` or `mouse.hideTyping`: ASCII alphanumerics joined by
/// single `.` or `-` separators, never starting or ending with one.
fn is_valid_id(value: &str) -> bool {
    let mut previous_separator = true; // also rejects a leading separator
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            previous_separator = false;
        } else if matches!(ch, '.' | '-') && !previous_separator {
            previous_separator = true;
        } else {
            return false;
        }
    }
    !value.is_empty() && !previous_separator
}

/// Lowercase slug segments (`[a-z0-9-]`, no leading/trailing/double `-`),
/// used for suffixes, requirement codes and individual route segments.
fn is_valid_slug(value: &str) -> bool {
    let mut previous_hyphen = true; // also rejects a leading hyphen
    for ch in value.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            previous_hyphen = false;
        } else if ch == '-' && !previous_hyphen {
            previous_hyphen = true;
        } else {
            return false;
        }
    }
    !value.is_empty() && !previous_hyphen
}

/// Routes are slug segments joined by single `/`, e.g. `devices/mouse`.
fn is_valid_route(value: &str) -> bool {
    !value.is_empty() && value.split('/').all(is_valid_slug)
}

fn validate_locale(
    label: &str,
    rows: &[LocaleRow<'_>],
    catalog_ids: &BTreeSet<&str>,
) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for row in rows {
        for (field, value) in [
            ("id", row.id),
            ("title", row.title),
            ("alias", row.alias),
            ("breadcrumb", row.breadcrumb),
        ] {
            if value.trim().is_empty() {
                return Err(format!(
                    "{label} translation for {:?}: {field} must not be empty",
                    row.id
                ));
            }
        }
        if !ids.insert(row.id) {
            return Err(format!("{label} translation: duplicate id {:?}", row.id));
        }
    }
    if ids != *catalog_ids {
        let missing: Vec<_> = catalog_ids.difference(&ids).collect();
        let extra: Vec<_> = ids.difference(catalog_ids).collect();
        return Err(format!(
            "{label} translation keys do not match the catalog: missing {missing:?}, extra {extra:?}"
        ));
    }
    Ok(())
}

/// Check every runtime invariant of the compiled catalog. Returns the first
/// violation found as a human-readable message naming the offending entry.
pub(crate) fn validate_catalog(
    catalog: &[CatalogRow<'_>],
    requirements: &[RequirementRow<'_>],
    en: &[LocaleRow<'_>],
    fa: &[LocaleRow<'_>],
) -> Result<(), String> {
    if catalog.is_empty() {
        return Err("catalog must not be empty".to_owned());
    }

    let mut requirement_codes = BTreeSet::new();
    for row in requirements {
        if !is_valid_slug(row.code) {
            return Err(format!("invalid requirement code {:?}", row.code));
        }
        if !requirement_codes.insert(row.code) {
            return Err(format!("duplicate requirement code {:?}", row.code));
        }
        for (language, value) in [("en-US", row.en), ("fa-IR", row.fa)] {
            if value.trim().is_empty() {
                return Err(format!(
                    "requirement {:?}: {language} text must not be empty",
                    row.code
                ));
            }
        }
    }

    let mut ids = BTreeSet::new();
    let mut suffixes = BTreeSet::new();
    let mut link_routes = BTreeSet::new();
    for row in catalog {
        for (field, value) in [
            ("id", row.id),
            ("kind", row.kind),
            ("category", row.category),
            ("route", row.route),
        ] {
            if value.is_empty() {
                return Err(format!(
                    "catalog entry {:?}: {field} must not be empty",
                    row.id
                ));
            }
        }
        if !is_valid_id(row.id) {
            return Err(format!("invalid catalog id {:?}", row.id));
        }
        if !ids.insert(row.id) {
            return Err(format!("duplicate catalog id {:?}", row.id));
        }
        if !KINDS.contains(&row.kind) {
            return Err(format!(
                "catalog entry {:?}: unknown kind {:?}, expected one of {KINDS:?}",
                row.id, row.kind
            ));
        }
        if !is_valid_id(row.category) {
            return Err(format!(
                "catalog entry {:?}: invalid category {:?}",
                row.id, row.category
            ));
        }
        if !is_valid_route(row.route) {
            return Err(format!(
                "catalog entry {:?}: invalid route {:?}",
                row.id, row.route
            ));
        }
        if row.kind == "link" {
            if row.suffix.is_empty() {
                return Err(format!(
                    "catalog entry {:?}: link entries must have a suffix",
                    row.id
                ));
            }
            if !is_valid_slug(row.suffix) {
                return Err(format!(
                    "catalog entry {:?}: invalid suffix {:?}, expected [a-z0-9-]",
                    row.id, row.suffix
                ));
            }
            if !suffixes.insert(row.suffix) {
                return Err(format!("duplicate link suffix {:?}", row.suffix));
            }
            if !link_routes.insert(row.route) {
                return Err(format!("duplicate link route {:?}", row.route));
            }
        } else if !row.suffix.is_empty() {
            return Err(format!(
                "catalog entry {:?}: {} entries must not have a suffix",
                row.id, row.kind
            ));
        }
        if !row.hardware.is_empty() && !requirement_codes.contains(row.hardware) {
            return Err(format!(
                "catalog entry {:?}: unknown hardware {:?}, not in requirements.tsv",
                row.id, row.hardware
            ));
        }
        if !row.min_build.is_empty() {
            let digits = row.min_build.bytes().all(|b| b.is_ascii_digit())
                && !(row.min_build.len() > 1 && row.min_build.starts_with('0'));
            let build = digits.then(|| row.min_build.parse::<u32>().ok()).flatten();
            match build {
                Some(build) if (MIN_WINDOWS_BUILD..=MAX_WINDOWS_BUILD).contains(&build) => {}
                _ => {
                    return Err(format!(
                        "catalog entry {:?}: invalid min_build {:?}, expected a Windows build in {MIN_WINDOWS_BUILD}..={MAX_WINDOWS_BUILD}",
                        row.id, row.min_build
                    ));
                }
            }
        }
    }

    let by_id: BTreeMap<&str, &CatalogRow<'_>> = catalog.iter().map(|row| (row.id, row)).collect();
    for row in catalog {
        if row.kind == "nav" && row.category != row.id {
            return Err(format!(
                "catalog entry {:?}: nav category must equal its own id, got {:?}",
                row.id, row.category
            ));
        }
        match by_id.get(row.category) {
            None => {
                return Err(format!(
                    "catalog entry {:?}: category {:?} does not exist",
                    row.id, row.category
                ));
            }
            Some(category) if category.kind != "nav" => {
                return Err(format!(
                    "catalog entry {:?}: category {:?} is a {} entry, not nav",
                    row.id, row.category, category.kind
                ));
            }
            Some(_) => {}
        }
    }

    validate_locale("en-US", en, &ids)?;
    validate_locale("fa-IR", fa, &ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_catalog() -> Vec<CatalogRow<'static>> {
        vec![
            CatalogRow {
                id: "home",
                kind: "nav",
                category: "home",
                route: "home",
                suffix: "",
                hardware: "",
                min_build: "",
            },
            CatalogRow {
                id: "home.toggle",
                kind: "direct",
                category: "home",
                route: "home/toggle",
                suffix: "",
                hardware: "battery",
                min_build: "22000",
            },
            CatalogRow {
                id: "home-settings",
                kind: "link",
                category: "home",
                route: "home/settings",
                suffix: "home-settings",
                hardware: "",
                min_build: "",
            },
        ]
    }

    fn validate_fixture(catalog: &[CatalogRow<'_>]) -> Result<(), String> {
        let requirements = [RequirementRow {
            code: "battery",
            en: "Requires a battery",
            fa: "نیاز به باتری دارد",
        }];
        let locales: Vec<LocaleRow<'_>> = catalog
            .iter()
            .map(|row| LocaleRow {
                id: row.id,
                title: "Title",
                alias: "alias",
                breadcrumb: "Home",
            })
            .collect();
        validate_catalog(catalog, &requirements, &locales, &locales)
    }

    fn assert_rejected(catalog: &[CatalogRow<'_>], needle: &str) {
        let error = validate_fixture(catalog).unwrap_err();
        assert!(
            error.contains(needle),
            "expected error containing {needle:?}, got {error:?}"
        );
    }

    #[test]
    fn valid_minimal_fixture_passes() {
        assert_eq!(validate_fixture(&valid_catalog()), Ok(()));
    }

    #[test]
    fn unknown_kind_rejected() {
        let mut catalog = valid_catalog();
        catalog[1].kind = "toggle";
        assert_rejected(&catalog, "unknown kind");
    }

    #[test]
    fn bad_category_rejected() {
        let mut catalog = valid_catalog();
        catalog[1].category = "missing";
        assert_rejected(&catalog, "does not exist");

        let mut catalog = valid_catalog();
        catalog[1].category = "home-settings"; // exists, but is a link
        assert_rejected(&catalog, "not nav");

        let mut catalog = valid_catalog();
        catalog.push(CatalogRow {
            id: "other",
            kind: "nav",
            category: "home", // nav entries are their own category
            route: "other",
            suffix: "",
            hardware: "",
            min_build: "",
        });
        assert_rejected(&catalog, "nav category must equal its own id");
    }

    #[test]
    fn link_without_suffix_rejected() {
        let mut catalog = valid_catalog();
        catalog[2].suffix = "";
        assert_rejected(&catalog, "link entries must have a suffix");
    }

    #[test]
    fn non_link_with_suffix_rejected() {
        for index in [0, 1] {
            let mut catalog = valid_catalog();
            catalog[index].suffix = "home-settings";
            assert_rejected(&catalog, "must not have a suffix");
        }
        for kind in ["info", "manual"] {
            let mut catalog = valid_catalog();
            catalog[1].kind = kind;
            catalog[1].suffix = "home-settings";
            assert_rejected(&catalog, "must not have a suffix");
        }
    }

    #[test]
    fn duplicate_suffix_and_link_route_rejected() {
        let mut catalog = valid_catalog();
        let mut extra = catalog[2];
        extra.id = "home-other";
        extra.route = "home/other";
        catalog.push(extra); // same suffix as home-settings
        assert_rejected(&catalog, "duplicate link suffix");

        let mut catalog = valid_catalog();
        let mut extra = catalog[2];
        extra.id = "home-other";
        extra.suffix = "home-other";
        catalog.push(extra); // same route as home-settings
        assert_rejected(&catalog, "duplicate link route");
    }

    #[test]
    fn unknown_hardware_rejected() {
        let mut catalog = valid_catalog();
        catalog[1].hardware = "warp-drive";
        assert_rejected(&catalog, "unknown hardware");
    }

    #[test]
    fn bad_min_build_rejected() {
        for min_build in ["abc", "10239", "100000", "022000", "+22000", "22000.0"] {
            let mut catalog = valid_catalog();
            catalog[1].min_build = min_build;
            assert_rejected(&catalog, "invalid min_build");
        }
    }

    #[test]
    fn bad_id_rejected() {
        for id in ["", "bad id", "-bad", "bad-", "bad..id", "bad/id", "bäd"] {
            let mut catalog = valid_catalog();
            catalog[1].id = id;
            assert_rejected(
                &catalog,
                if id.is_empty() {
                    "must not be empty"
                } else {
                    "invalid catalog id"
                },
            );
        }
    }

    #[test]
    fn bad_route_rejected() {
        for route in [
            "",
            "/home",
            "home/",
            "home//toggle",
            "Home",
            "home_toggle",
            "home/-toggle",
            "home/toggle page",
        ] {
            let mut catalog = valid_catalog();
            catalog[1].route = route;
            assert_rejected(
                &catalog,
                if route.is_empty() {
                    "must not be empty"
                } else {
                    "invalid route"
                },
            );
        }
    }

    #[test]
    fn duplicate_id_and_empty_requirement_text_rejected() {
        let mut catalog = valid_catalog();
        catalog[1].id = "home";
        assert_rejected(&catalog, "duplicate catalog id");

        let catalog = valid_catalog();
        let requirements = [RequirementRow {
            code: "battery",
            en: "Requires a battery",
            fa: "  ",
        }];
        let locales: Vec<LocaleRow<'_>> = catalog
            .iter()
            .map(|row| LocaleRow {
                id: row.id,
                title: "Title",
                alias: "alias",
                breadcrumb: "Home",
            })
            .collect();
        let error = validate_catalog(&catalog, &requirements, &locales, &locales).unwrap_err();
        assert!(error.contains("fa-IR text must not be empty"), "{error}");
    }
}
