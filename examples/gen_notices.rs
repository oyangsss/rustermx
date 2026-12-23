//! Writes `THIRD-PARTY-LICENSES.txt`: the licences of every library that is
//! part of the Windows, Linux and macOS programs, and of the bundled fonts. Run it
//! after changing dependencies; CI checks that it is up to date:
//!
//! ```text
//! cargo run --example gen_notices            # write
//! cargo run --example gen_notices -- --check # compare
//! ```

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

const FILE: &str = "THIRD-PARTY-LICENSES.txt";
const TARGETS: [&str; 4] = [
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
];
const RULE: &str =
    "--------------------------------------------------------------------------------";

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// The packages linked into the program for `target`, without itself.
fn packages(target: &str) -> Vec<Value> {
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1"])
        .args(["--filter-platform", target])
        .output()
        .expect("cargo metadata");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: Value = serde_json::from_slice(&out.stdout).expect("metadata is JSON");
    let nodes: BTreeMap<&str, &Value> = list(&meta["resolve"]["nodes"])
        .iter()
        .map(|n| (text(&n["id"]), n))
        .collect();
    let root = text(&meta["resolve"]["root"]);
    let (mut seen, mut todo) = (BTreeSet::from([root]), vec![root]);
    while let Some(id) = todo.pop() {
        for d in list(&nodes[id]["deps"]) {
            // Not those only used to build or test.
            let linked = list(&d["dep_kinds"]).iter().any(|k| k["kind"].is_null());
            if linked && seen.insert(text(&d["pkg"])) {
                todo.push(text(&d["pkg"]));
            }
        }
    }
    seen.remove(root);
    list(&meta["packages"])
        .iter()
        .filter(|p| seen.contains(text(&p["id"])))
        .cloned()
        .collect()
}

fn read(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let lines: Vec<String> = String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|l| l.trim_end().to_string())
        .collect();
    lines.join("\n").trim_matches('\n').to_string()
}

/// The files in `dir` whose name in capitals is `wanted`, sorted by name.
fn read_dir(dir: &Path, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            wanted(&n.to_ascii_uppercase())
        })
        .collect();
    files.sort();
    files.iter().map(|p| read(p)).collect()
}

fn licence_texts(dir: &Path) -> Vec<String> {
    const STARTS: [&str; 5] = ["LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"];
    read_dir(dir, |n| STARTS.iter().any(|s| n.starts_with(s)))
}

fn main() {
    let mut libraries = BTreeMap::new();
    // Equal texts are printed once, with the names of all they belong to.
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in TARGETS.iter().flat_map(|t| packages(t)) {
        let name = format!("{} {}", text(&p["name"]), text(&p["version"]));
        let dir = Path::new(text(&p["manifest_path"])).parent().unwrap();
        // egui's fonts have their licences next to them.
        let fonts = read_dir(&dir.join("fonts"), |n| n.ends_with(".TXT"));
        for t in licence_texts(dir).into_iter().chain(fonts) {
            texts.entry(t).or_default().insert(name.clone());
        }
        libraries.insert(name, p);
    }
    for dir in ["assets/fonts", "assets/fonts/terminal"] {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(font) = n.strip_suffix("-OFL.txt") {
                let owner = format!("{font} (font)");
                texts.entry(read(&e.path())).or_default().insert(owner);
            }
        }
    }

    let mut out = String::from(
        "RustermX contains the software and fonts listed here. The texts of their\n\
         licences follow the list. Where a choice of licences is given, RustermX uses\n\
         the MIT or the Apache-2.0 licence if it is among them.\n\n",
    );
    for (name, p) in &libraries {
        let _ = writeln!(out, "{name}: {}", text(&p["license"]));
        if !text(&p["repository"]).is_empty() {
            let _ = writeln!(out, "    {}", text(&p["repository"]));
        }
    }
    for (licence, owners) in &texts {
        let owners: Vec<&str> = owners.iter().map(String::as_str).collect();
        let _ = write!(
            out,
            "\n{RULE}\n{}\n{RULE}\n\n{licence}\n",
            owners.join(", ")
        );
    }

    if std::env::args().any(|a| a == "--check") {
        let old = std::fs::read_to_string(FILE).unwrap_or_default();
        if old.replace("\r\n", "\n") != out {
            eprintln!("{FILE} is out of date: cargo run --example gen_notices");
            std::process::exit(1);
        }
    } else {
        std::fs::write(FILE, &out).unwrap();
    }
    println!("{} libraries, {} texts", libraries.len(), texts.len());
}
