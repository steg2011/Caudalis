//! Spec 018, AC1: `docs/coverage.md` names every test of every invariant.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Where a test runs.
const TIERS: [&str; 3] = ["In one crate", "In simulation", "Against real servers"];

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// The invariants that the name of a test claims: the numbers after `inv_`.
fn claims(name: &str) -> Vec<u32> {
    let Some((_, after)) = name.split_once("inv_") else {
        return Vec::new();
    };
    let parts = after.split('_');
    let numbers = parts.map_while(|part| (part.len() == 2).then(|| part.parse().ok()).flatten());
    numbers.collect()
}

/// The functions of a source file that have a test attribute.
fn tests(source: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut marked = false;
    for line in source.lines().map(str::trim_start) {
        if line.starts_with("#[test]") || line.starts_with("#[tokio::test") {
            marked = true;
        } else if let Some((before, after)) = line.split_once("fn ")
            && matches!(before, "" | "async ")
            && std::mem::take(&mut marked)
        {
            found.push(after.split(['(', '<']).next().unwrap());
        }
    }
    found
}

/// The tests of each invariant in each tier, with the crate in front.
fn covered() -> BTreeMap<u32, [BTreeSet<String>; 3]> {
    let mut covered: BTreeMap<u32, [BTreeSet<String>; 3]> = BTreeMap::new();
    let mut found = Vec::new();
    for dir in ["crates", "plugins"] {
        sources(&Path::new(ROOT).join(dir), &mut found);
    }
    for path in found {
        let inside = path.strip_prefix(ROOT).unwrap();
        let package = inside.components().nth(1).unwrap().as_os_str();
        let package = package.to_str().unwrap();
        let tier = match package {
            "sim" => 1,
            "integration" => 2,
            _ => 0,
        };
        for test in tests(&fs::read_to_string(&path).unwrap()) {
            for invariant in claims(test) {
                let tiers = covered.entry(invariant).or_default();
                tiers[tier].insert(format!("{package}: {test}"));
            }
        }
    }
    covered
}

/// The IDs and rules in `docs/invariants.md`.
fn invariants() -> BTreeMap<u32, String> {
    let text = fs::read_to_string(Path::new(ROOT).join("docs/invariants.md")).unwrap();
    let rows = text.lines().filter_map(|line| line.strip_prefix("| INV-"));
    let rows = rows.map(|row| {
        let mut cells = row.split(" | ");
        let id = cells.next().unwrap().parse().unwrap();
        (id, cells.next().unwrap().to_owned())
    });
    rows.collect()
}

/// What a person has written about an invariant, which is kept.
fn notes(matrix: &str) -> BTreeMap<u32, String> {
    let sections = matrix.split("\n## INV-").skip(1);
    let notes = sections.filter_map(|section| {
        let id = section.get(..2)?.parse().ok()?;
        let missing = section.lines().filter(|line| line.starts_with("Missing: "));
        Some((id, missing.collect::<Vec<_>>().join("\n")))
    });
    notes.collect()
}

fn page(notes: &BTreeMap<u32, String>) -> String {
    let mut page = String::from(
        "# Which test covers which invariant\n\n\
         Made from the names of the tests by `UPDATE_GOLDEN=1 cargo nextest run -p caudalis-sim --test \
         coverage`, which\nkeeps the lines that begin with `Missing:`. The same test fails when this file \
         is not up to date. `docs/audit.md`\nsays how much each test is worth.\n\n\
         Beside these, every run of the simulator, whatever its test is called, checks INV-01, 02, 04 to 07, \
         09 to 16,\n18, 19, 21 to 25 and 31 to 33 against the history of that run. `crates/sim/tests/checkers.rs` tests \
         the checkers.\n",
    );
    let covered = covered();
    for (id, rule) in invariants() {
        write!(page, "\n## INV-{id:02}\n\n{rule}\n").unwrap();
        if let Some(note) = notes.get(&id).filter(|note| !note.is_empty()) {
            write!(page, "\n{note}\n").unwrap();
        }
        let none = Default::default();
        let tiers = TIERS.iter().zip(covered.get(&id).unwrap_or(&none));
        for (tier, tests) in tiers.filter(|(_, tests)| !tests.is_empty()) {
            write!(page, "\n{tier}:\n\n").unwrap();
            for test in tests {
                let (package, test) = test.split_once(": ").unwrap();
                writeln!(page, "- `{package}` {test}").unwrap();
            }
        }
    }
    page
}

#[test]
fn the_matrix_names_every_test_of_every_invariant() {
    let path = Path::new(ROOT).join("docs/coverage.md");
    let before = fs::read_to_string(&path).unwrap_or_default();
    let now = page(&notes(&before));
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        fs::write(&path, &now).unwrap();
    }
    let known: BTreeSet<_> = invariants().into_keys().collect();
    let covered: BTreeSet<_> = covered().into_keys().collect();
    assert_eq!(covered, known, "every invariant has a test, and no other");
    assert!(
        fs::read_to_string(&path).unwrap_or_default() == now,
        "run it again with UPDATE_GOLDEN=1"
    );
}

#[test]
fn what_a_name_claims() {
    assert_eq!(claims("inv_05_06_match_the_reference"), [5, 6]);
    assert_eq!(claims("no_such_thing"), []);
    assert_eq!(claims("adr_0008_inv_22_and_10_more"), [22]);
    let source =
        "#[test]\nfn inv_01_a() {}\nfn inv_02_helper() {}\n    #[tokio::test]\n    async fn b() {}";
    assert_eq!(tests(source), ["inv_01_a", "b"]);
}
