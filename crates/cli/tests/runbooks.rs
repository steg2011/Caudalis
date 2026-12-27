//! Spec 017: the runbooks say what the code does.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use caudalis_core::{Alarm, STANDING_KINDS};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn files(dir: &Path, extension: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && !path.ends_with("target") {
            files(&path, extension, found);
        } else if path.extension().is_some_and(|e| e == extension) {
            found.push(path);
        }
    }
}

/// Every file of a kind in these directories, with its text.
fn read(dirs: &[&str], extension: &str) -> BTreeMap<PathBuf, String> {
    let mut found = Vec::new();
    for dir in dirs {
        files(&Path::new(ROOT).join(dir), extension, &mut found);
    }
    let text = |path: PathBuf| {
        (
            path.canonicalize().unwrap(),
            fs::read_to_string(&path).unwrap(),
        )
    };
    found.into_iter().map(text).collect()
}

fn runbooks() -> BTreeMap<PathBuf, String> {
    let found = read(&["docs/runbooks"], "md");
    assert!(found.len() > 5);
    found
}

/// The texts between two marks.
fn between<'a>(text: &'a str, from: &'a str, to: &'a str) -> impl Iterator<Item = &'a str> {
    let parts = text.split(from).skip(1);
    parts.filter_map(move |part| Some(part.split_once(to)?.0))
}

/// What is in code, in a line or a block of its own.
fn code(text: &str) -> Vec<String> {
    let blocks = text.split("```");
    let mut code: Vec<String> = Vec::new();
    for (i, part) in blocks.enumerate() {
        if i % 2 == 1 {
            code.extend(part.lines().skip(1).map(str::to_owned));
        } else {
            let spans = part.split('`').skip(1).step_by(2);
            code.extend(spans.map(|span| span.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    code
}

/// The names that GitHub gives to headings.
fn anchors(text: &str) -> BTreeSet<String> {
    let headings = text.lines().filter(|line| line.starts_with('#'));
    let name = |line: &str| -> String {
        let title = line.trim_start_matches('#').trim().to_lowercase();
        let kept = title
            .chars()
            .filter(|c| c.is_alphanumeric() || " -_".contains(*c));
        kept.map(|c| if c == ' ' { '-' } else { c }).collect()
    };
    headings.map(name).collect()
}

/// AC1.
#[test]
fn inv_14_19_every_alarm_is_explained() {
    let text = fs::read_to_string(Path::new(ROOT).join("docs/runbooks/alarms.md")).unwrap();
    let explained: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("## ")).collect();
    let kinds = Alarm::KINDS.into_iter().chain(STANDING_KINDS);
    assert_eq!(explained, kinds.collect::<Vec<_>>());
    for section in text.split("\n## ").skip(1) {
        for part in ["**What it means.**", "**By itself.**", "**Do.**"] {
            assert!(section.contains(part), "{part} {section}");
        }
    }
}

/// AC2.
#[test]
fn links_lead_somewhere() {
    let mut linked = BTreeSet::new();
    let runbooks = runbooks();
    for (path, text) in &runbooks {
        for link in between(text, "](", ")") {
            let (file, anchor) = link.split_once('#').unwrap_or((link, ""));
            let target = match file {
                "" => path.clone(),
                file => path.parent().unwrap().join(file),
            };
            let target = target.canonicalize();
            let target = target.unwrap_or_else(|_| panic!("{link} in {}", path.display()));
            let there = anchors(&fs::read_to_string(&target).unwrap());
            assert!(
                anchor.is_empty() || there.contains(anchor),
                "{link} in {}: {there:?}",
                path.display()
            );
            linked.insert(target);
        }
    }
    let lost: Vec<_> = runbooks.keys().filter(|p| !linked.contains(*p)).collect();
    // Nothing leads back to the first page.
    assert!(
        lost.iter().all(|path| path.ends_with("README.md")),
        "{lost:?}"
    );
}

/// AC2: whoever types what a runbook says must not be told that there is no such thing.
#[test]
fn what_they_name_exists() {
    let sources = read(&["crates", "plugins"], "rs");
    let sources: String = sources
        .into_iter()
        .filter(|(path, _)| !path.ends_with("runbooks.rs"))
        .map(|(_, text)| text)
        .collect();
    let settings = ["node.conf", "fp-agent.conf", "cli.conf"]
        .map(|name| fs::read_to_string(Path::new(ROOT).join("deploy/config").join(name)).unwrap());
    let settings = settings.concat();
    let usage = caudalis_cli::USAGE;
    let mut commands = 0;
    let mut texts = runbooks();
    let readme = Path::new(ROOT).join("deploy/README.md");
    texts.insert(readme.clone(), fs::read_to_string(readme).unwrap());
    for (path, text) in texts {
        let path = path.display();
        for word in code(&text) {
            if let Some(command) = word.strip_prefix("caudalis ") {
                let mut words = command.split(' ');
                let known = match (words.next().unwrap(), words.next()) {
                    (first @ ("config" | "history"), Some(second)) => format!("{first} {second}"),
                    (first, _) => first.to_owned(),
                };
                assert!(
                    usage.contains(&format!("\n  {known} ")),
                    "{command:?} in {path}"
                );
                commands += 1;
            }
            if word.starts_with("caudalis_") {
                let end = word.find(|c: char| !c.is_ascii_lowercase() && c != '_');
                let metric = &word[..end.unwrap_or(word.len())];
                assert!(
                    sources.contains(&format!("\"{metric}\"")),
                    "{metric} in {path}"
                );
            }
        }
        for name in text.split("Tried by:").skip(1) {
            let name = name.split("\n\n").next().unwrap();
            let tests = code(name);
            assert!(
                !tests.is_empty() || name.contains("nobody has tried this"),
                "{name}"
            );
            for test in tests {
                assert!(sources.contains(&format!("fn {test}(")), "{test} in {path}");
            }
        }
    }
    assert!(commands > 20);
    for setting in [
        "plan-timeout",
        "algorithm-timeout",
        "claim-hold",
        "buffer",
        "expiry-tolerance",
    ] {
        assert!(settings.contains(&format!("\n#{setting} ")), "{setting}");
    }
}

/// Each section that tells what to do says whether anybody has tried it.
#[test]
fn each_procedure_says_who_has_tried_it() {
    for (path, text) in runbooks() {
        if ["README.md", "alarms.md"]
            .iter()
            .any(|name| path.ends_with(name))
        {
            continue;
        }
        for section in text.split("\n## ").skip(1) {
            let told = section.contains("Tried by:") || !section.contains("\n1. ");
            assert!(told, "{}: {section}", path.display());
        }
    }
}
