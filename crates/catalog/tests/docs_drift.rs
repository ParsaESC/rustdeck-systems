//! Documentation drift checks: the README command table and the coverage
//! matrix are hand-written, so fail here when they stop matching the CLI
//! subcommands or the compiled catalog. Runs under `cargo test -p catalog`
//! in the existing CI verify job; no network or Windows APIs involved.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn repo_file(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Variant names of a clap subcommand enum in the CLI source, in order.
/// Variants sit at four-space indent; fields and attributes do not match
/// the `Name,` / `Name {` shapes at that indent.
fn enum_variants(source: &str, enum_name: &str) -> Vec<String> {
    let start = source
        .find(&format!("enum {enum_name}"))
        .unwrap_or_else(|| panic!("enum {enum_name} not found in CLI source"));
    let body = &source[start..];
    let mut variants = Vec::new();
    for line in body.lines().skip(1) {
        if line == "}" {
            break;
        }
        let Some(rest) = line.strip_prefix("    ") else {
            continue;
        };
        if rest.starts_with(char::is_whitespace) || rest.starts_with('#') {
            continue;
        }
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let tail = rest[name.len()..].trim_start();
        if !name.is_empty()
            && name.starts_with(char::is_uppercase)
            && (tail.starts_with(',') || tail.starts_with('{'))
        {
            variants.push(name);
        }
    }
    variants
}

fn kebab(variant: &str) -> String {
    let mut out = String::new();
    for (i, c) in variant.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('-');
        }
        out.extend(c.to_lowercase());
    }
    out
}

#[test]
fn readme_documents_every_cli_command() {
    let cli = repo_file("crates/cli/src/lib.rs");
    let readme = repo_file("README.md");

    let mut commands: Vec<String> = enum_variants(&cli, "Command")
        .iter()
        .map(|v| kebab(v))
        .collect();
    // `profile` itself takes a subcommand; document the leaves.
    commands.retain(|c| c != "profile");
    for sub in enum_variants(&cli, "ProfileCommand") {
        commands.push(format!("profile {}", kebab(&sub)));
    }
    assert!(
        commands.len() >= 10,
        "parsed suspiciously few CLI commands: {commands:?}"
    );
    for command in &commands {
        assert!(
            readme.contains(&format!("| `{command}")),
            "README command table is missing `{command}`; document it or the CLI drifted"
        );
    }
    for flag in [
        "--json",
        "--fa",
        "--dry-run",
        "--apply",
        "--output",
        "--map",
    ] {
        assert!(readme.contains(flag), "README does not mention {flag}");
    }
    // Every exit code the CLI can return is documented.
    for code in [
        "0 success",
        "1 ",
        "2 usage",
        "3 unavailable",
        "4 ",
        "5 ",
        "6 ",
    ] {
        assert!(
            readme.contains(code),
            "README exit-code list is missing {code:?}"
        );
    }
}

#[test]
fn coverage_matrix_matches_catalog() {
    let coverage = repo_file("docs/coverage.md");
    let entries = catalog::entries();

    let count = |kind: &str| entries.iter().filter(|e| e.kind == kind).count();
    let total = entries.len();
    let nav = count("nav");
    let suffixes: BTreeSet<&str> = entries.iter().filter_map(|e| e.suffix).collect();

    // Measure table agrees with the compiled catalog.
    for expected in [
        format!("| Discoverable by title in both languages | {total}/{total} |"),
        format!("| Direct controls | {}/{} |", count("direct"), total - nav),
        format!("| Read-only information | {0}/{0} |", count("info")),
        format!(
            "| Distinct documented URI suffixes indexed | {}/",
            suffixes.len()
        ),
        format!("Includes {nav} navigation destinations"),
    ] {
        assert!(
            coverage.contains(&expected),
            "docs/coverage.md measure table drifted; missing {expected:?}"
        );
    }

    // Matrix rows: one per catalog entry, ids exactly the catalog ids.
    let matrix = coverage
        .split_once("## Test matrix")
        .map(|(_, rest)| rest)
        .expect("coverage.md has a Test matrix section");
    let mut row_ids = Vec::new();
    for line in matrix.lines() {
        if !line.starts_with("| ") || line.contains("---") || line.starts_with("| Title") {
            continue;
        }
        let cells: Vec<&str> = line.split('|').collect();
        // | Title | Route | ID | Method | suffix | Condition | Result |
        if cells.len() < 8 {
            continue;
        }
        let id = cells[3].trim().trim_matches('`');
        if !id.is_empty() {
            row_ids.push(id.to_owned());
        }
    }
    let catalog_ids: BTreeSet<&str> = entries.iter().map(|e| e.id).collect();
    let row_set: BTreeSet<&str> = row_ids.iter().map(String::as_str).collect();
    assert_eq!(
        row_ids.len(),
        total,
        "coverage matrix has {} rows, catalog has {total} entries",
        row_ids.len()
    );
    assert_eq!(
        row_set, catalog_ids,
        "coverage matrix ids drifted from catalog ids"
    );
}
