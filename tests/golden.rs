//! Golden tests: each `tests/lexer/*.wh` file has a `.tokens` file next to it
//! holding the expected `whope inspect --tokens` output, errors included, and
//! each `tests/parser/*.wh` file has a `.ast` file with the `--ast` output.
//!
//! After an intended change, regenerate them with:
//!
//!     WHOPE_BLESS=1 cargo test --test golden
//!
//! and review the diff before committing.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use whope::inspect::{self, Stage};
use whope::parser;
use whope::span::SourceFile;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn wh_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wh"))
        .collect();
    files.sort();
    files
}

fn load(path: &Path) -> SourceFile {
    let name = path.strip_prefix(root()).unwrap().display().to_string();
    SourceFile::new(name, fs::read_to_string(path).unwrap())
}

fn check_golden(dir: &str, extension: &str, stage: Stage) {
    let bless = env::var_os("WHOPE_BLESS").is_some();
    let files = wh_files(&root().join(dir));
    assert!(!files.is_empty(), "no golden inputs found in {dir}");

    let mut failures = Vec::new();
    for path in files {
        let actual = inspect::report(&load(&path), stage);
        let expected_path = path.with_extension(extension);
        if bless {
            fs::write(&expected_path, &actual).unwrap();
            continue;
        }
        match fs::read_to_string(&expected_path) {
            Ok(expected) if expected == actual => {}
            Ok(expected) => failures.push(first_difference(&path, &expected, &actual)),
            Err(_) => failures.push(format!(
                "{}: missing {} (run with WHOPE_BLESS=1 to create it)",
                path.display(),
                expected_path.display()
            )),
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

#[test]
fn lexer_golden_files() {
    check_golden("tests/lexer", "tokens", Stage::Tokens);
}

#[test]
fn parser_golden_files() {
    check_golden("tests/parser", "ast", Stage::Ast);
}

#[test]
fn examples_parse_without_errors() {
    for path in wh_files(&root().join("examples")) {
        let file = load(&path);
        let result = parser::parse(&file.text);
        let errors: Vec<String> = result.diagnostics.iter().map(|d| d.render(&file)).collect();
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }
}

/// Half-typed code is the normal state of a file in an editor: the parser must
/// never panic or hang on it, wherever the text stops.
#[test]
fn parser_survives_every_truncation() {
    let mut inputs = wh_files(&root().join("tests/parser"));
    inputs.extend(wh_files(&root().join("examples")));
    for path in inputs {
        let text = fs::read_to_string(&path).unwrap();
        for (end, _) in text.char_indices() {
            let _ = parser::parse(&text[..end]);
        }
    }
}

fn first_difference(path: &Path, expected: &str, actual: &str) -> String {
    let mut expected_lines = expected.lines();
    let mut actual_lines = actual.lines();
    let mut line = 1;
    loop {
        match (expected_lines.next(), actual_lines.next()) {
            (Some(e), Some(a)) if e == a => line += 1,
            (e, a) => {
                return format!(
                    "{}: output differs at line {line}\n  expected: {}\n  actual:   {}",
                    path.display(),
                    e.unwrap_or("<end>"),
                    a.unwrap_or("<end>")
                );
            }
        }
    }
}
