use std::{collections::BTreeMap, env, fs, path::Path};

mod validate {
    include!("validate.rs");
}

use validate::{CatalogRow, LocaleRow, RequirementRow, validate_catalog};

fn table(path: &str, fields: usize) -> Vec<Vec<String>> {
    println!("cargo:rerun-if-changed={path}");
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|line| {
            let row: Vec<_> = line.split('\t').map(str::to_owned).collect();
            assert_eq!(row.len(), fields, "invalid row in {path} {line}");
            row
        })
        .collect()
}

fn locales<'a>(rows: &'a [Vec<String>]) -> Vec<LocaleRow<'a>> {
    rows.iter()
        .map(|row| LocaleRow {
            id: &row[0],
            title: &row[1],
            alias: &row[2],
            breadcrumb: &row[3],
        })
        .collect()
}

fn by_id(rows: &[Vec<String>]) -> BTreeMap<&str, &Vec<String>> {
    rows.iter().map(|row| (row[0].as_str(), row)).collect()
}

fn main() {
    let en_rows = table("../../assets/locales/en-US/catalog.tsv", 4);
    let fa_rows = table("../../assets/locales/fa-IR/catalog.tsv", 4);
    let requirement_rows = table("requirements.tsv", 3);
    let catalog_rows = table("catalog.tsv", 7);

    let catalog: Vec<CatalogRow<'_>> = catalog_rows
        .iter()
        .map(|row| CatalogRow {
            id: &row[0],
            kind: &row[1],
            category: &row[2],
            route: &row[3],
            suffix: &row[4],
            hardware: &row[5],
            min_build: &row[6],
        })
        .collect();
    let requirements: Vec<RequirementRow<'_>> = requirement_rows
        .iter()
        .map(|row| RequirementRow {
            code: &row[0],
            en: &row[1],
            fa: &row[2],
        })
        .collect();
    if let Err(error) = validate_catalog(
        &catalog,
        &requirements,
        &locales(&en_rows),
        &locales(&fa_rows),
    ) {
        panic!("invalid catalog: {error}");
    }

    let en = by_id(&en_rows);
    let fa = by_id(&fa_rows);
    let requirement_text = by_id(&requirement_rows);

    let mut out = String::from("static ENTRIES:&[Entry]=&[\n");
    // Preserve original page order.
    for row in &catalog {
        let (id, kind, category, route, hardware) =
            (row.id, row.kind, row.category, row.route, row.hardware);
        let suffix = (!row.suffix.is_empty()).then_some(row.suffix);
        let min_build = (!row.min_build.is_empty()).then(|| row.min_build.parse::<u32>().unwrap());
        let mut req = vec![String::new(); 2];
        if !hardware.is_empty() {
            req.clone_from_slice(&requirement_text[hardware][1..]);
        }
        if let Some(b) = min_build {
            for (s, prefix) in req
                .iter_mut()
                .zip(["Requires Windows build", "حداقل بیلد ویندوز"])
            {
                if !s.is_empty() {
                    s.push_str(" · ")
                }
                s.push_str(&format!("{prefix} {b}"));
            }
        }
        let titles = [&en[id][1], &fa[id][1]];
        let aliases = [&en[id][2], &fa[id][2]];
        let paths = [&en[id][3], &fa[id][3]];
        out.push_str(&format!("Entry{{id:{id:?},kind:{kind:?},category:{category:?},route:{route:?},suffix:{suffix:?},hardware:{hardware:?},min_build:{min_build:?},en:{:?},fa:{:?},alias:{aliases:?},breadcrumb:{paths:?},requirements:{req:?}}},\n",titles[0],titles[1]));
    }
    out.push_str("];\n");
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("catalog.rs"),
        out,
    )
    .unwrap();
}
