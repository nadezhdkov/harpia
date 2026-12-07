//! Golden tests: each `.hp` file has a file next to it with the expected output.
//!
//! - `tests/lexer/*.tokens`: `harpia inspect --tokens`, errors included;
//! - `tests/parser/*.ast`: `harpia inspect --ast`;
//! - `tests/check/*.hir`: `harpia inspect --hir`, the checked program or its errors;
//! - `tests/recursion/*.rec`: `harpia inspect --recursion`, the recursion report or the errors;
//! - `tests/project/*.out`: what `harpia.toml` files (`*.toml`) make of the manifest reader;
//! - `tests/fmt/*.out`: what `harpia fmt` makes of the file, or its errors;
//! - `tests/test/*.out`: what `harpia test` prints for the file's `@test` functions;
//! - `tests/run/*.out`: what the compiled program prints. When it fails, the
//!   file also holds its error output and exit code. A `.in` file next to the
//!   program is its standard input. Programs run in a temporary directory.
//!
//! After an intended change, regenerate them with:
//!
//!     HARPIA_BLESS=1 cargo test --test golden
//!
//! and review the diff before committing.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use harpia::driver::{self, WorkDir};
use harpia::formatter::{self, FormatError};
use harpia::inspect::{self, Stage};
use harpia::parser;
use harpia::project;
use harpia::sema::Purpose;
use harpia::span::SourceFile;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn hp_files(dir: &Path) -> Vec<PathBuf> {
    files_with(dir, "hp")
}

fn files_with(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == extension))
        .collect();
    files.sort();
    files
}

fn load(path: &Path) -> SourceFile {
    // `/` on every system, so expected outputs are the same on Windows.
    let name = path
        .strip_prefix(root())
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    SourceFile::new(name, fs::read_to_string(path).unwrap())
}

fn check_golden(dir: &str, extension: &str, stage: Stage) {
    compare_golden(dir, extension, |path| inspect::report(&load(path), stage));
}

fn compare_golden(dir: &str, extension: &str, produce: impl Fn(&Path) -> String) {
    compare_golden_of(dir, "hp", extension, produce);
}

/// Like `compare_golden`, for inputs that are not `.hp` files.
fn compare_golden_of(dir: &str, input: &str, extension: &str, produce: impl Fn(&Path) -> String) {
    let bless = env::var_os("HARPIA_BLESS").is_some();
    let files = files_with(&root().join(dir), input);
    assert!(!files.is_empty(), "no golden inputs found in {dir}");

    let mut failures = Vec::new();
    for path in files {
        let actual = produce(&path);
        let expected_path = path.with_extension(extension);
        if bless {
            fs::write(&expected_path, &actual).unwrap();
            continue;
        }
        match fs::read_to_string(&expected_path) {
            Ok(expected) if expected == actual => {}
            Ok(expected) => failures.push(first_difference(&path, &expected, &actual)),
            Err(_) => failures.push(format!(
                "{}: missing {} (run with HARPIA_BLESS=1 to create it)",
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
fn check_golden_files() {
    check_golden("tests/check", "hir", Stage::Hir);
}

#[test]
fn recursion_golden_files() {
    check_golden("tests/recursion", "rec", Stage::Recursion);
}

#[test]
fn manifest_golden_files() {
    compare_golden_of("tests/project", "toml", "out", |path| {
        let text = fs::read_to_string(path).unwrap();
        let name = format!(
            "tests/project/{}",
            path.file_name().unwrap().to_string_lossy()
        );
        match project::parse_manifest(&text) {
            Ok(manifest) => format!("{manifest:#?}\n"),
            Err(diagnostics) => {
                let file = SourceFile::new(name, text);
                diagnostics.iter().map(|d| d.render(&file)).collect()
            }
        }
    });
}

#[test]
fn fmt_golden_files() {
    compare_golden("tests/fmt", "out", |path| {
        let file = load(path);
        match formatter::format(&file.text) {
            Ok(text) => text,
            Err(FormatError::Invalid(diagnostics)) => {
                diagnostics.iter().map(|d| d.render(&file)).collect()
            }
            Err(FormatError::Internal(message)) => format!("internal error: {message}\n"),
        }
    });
}

/// Compiles each program with the C compiler, runs it and records its output.
#[test]
fn run_golden_files() {
    if driver::c_compiler().is_none() {
        eprintln!("skipping run tests: no C compiler found");
        return;
    }
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    compare_golden("tests/run", "out", |path| {
        let file = load(path);
        let exe = work
            .path
            .join(path.file_stem().unwrap())
            .with_extension(env::consts::EXE_EXTENSION);
        if driver::build(&file, &exe).is_err() {
            return format!("{}: does not compile\n", file.name);
        }
        // Programs run in the temporary directory, so files they write stay out of the repository.
        let mut child = Command::new(&exe)
            .current_dir(&work.path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = fs::read(path.with_extension("in")).unwrap_or_default();
        child.stdin.take().unwrap().write_all(&input).unwrap();
        let output = child.wait_with_output().unwrap();

        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        let code = output.status.code().unwrap_or(-1);
        if code != 0 || !output.stderr.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("--- stderr\n");
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            text.push_str(&format!("--- exit code {code}\n"));
        }
        text
    });
}

/// Runs the `@test` functions of each file, as `harpia test` does, and records its report.
#[test]
fn test_golden_files() {
    if driver::c_compiler().is_none() {
        eprintln!("skipping test runner tests: no C compiler found");
        return;
    }
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    compare_golden("tests/test", "out", |path| {
        let file = load(path);
        match driver::run_tests(&file, None, Some(&work.path), Some(Duration::from_secs(3))) {
            Ok(run) => run.report(),
            Err(_) => format!("{}: does not compile\n", file.name),
        }
    });
}

/// Every example program is written in the language as it is today, so it checks without errors.
#[test]
fn examples_check_without_errors() {
    for path in hp_files(&root().join("examples")) {
        let file = load(&path);
        if let Err(diagnostics) = driver::check(&file) {
            let errors: Vec<String> = diagnostics.iter().map(|d| d.render(&file)).collect();
            panic!("{}", errors.join("\n"));
        }
    }
}

#[test]
fn examples_parse_without_errors() {
    for path in hp_files(&root().join("examples")) {
        let file = load(&path);
        let result = parser::parse(&file.text);
        let errors: Vec<String> = result.diagnostics.iter().map(|d| d.render(&file)).collect();
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }
}

/// The formatter never changes what a program means (it checks its own tokens, so `Ok` is the proof) and
/// formatting twice is the same as formatting once, for every program in the repository.
#[test]
fn formatting_is_stable() {
    let mut inputs = Vec::new();
    for dir in [
        "tests/fmt",
        "tests/parser",
        "tests/check",
        "tests/recursion",
        "tests/test",
        "tests/run",
        "examples",
    ] {
        inputs.extend(hp_files(&root().join(dir)));
    }
    for path in inputs {
        let text = fs::read_to_string(&path).unwrap();
        let once = match formatter::format(&text) {
            Ok(once) => once,
            // The programs that exist to show syntax errors are not formatted.
            Err(FormatError::Invalid(_)) => continue,
            Err(FormatError::Internal(message)) => panic!("{}: {message}", path.display()),
        };
        let twice = formatter::format(&once)
            .unwrap_or_else(|_| panic!("{}: output does not parse", path.display()));
        assert_eq!(once, twice, "{}: formatting is not stable", path.display());
    }
}

/// The examples are what people read first, so they are written the way `harpia fmt` writes them.
#[test]
fn examples_are_formatted() {
    for path in hp_files(&root().join("examples")) {
        let text = fs::read_to_string(&path).unwrap();
        let formatted = formatter::format(&text).ok().unwrap();
        assert_eq!(
            text,
            formatted,
            "{} is not formatted: run `harpia fmt`",
            path.display()
        );
    }
}

/// Half-typed code is the normal state of a file in an editor: the parser and
/// the checker must never panic or hang on it, wherever the text stops. When
/// what is left checks, the recursion report must not panic either.
#[test]
fn compiler_survives_every_truncation() {
    let mut inputs = hp_files(&root().join("tests/parser"));
    inputs.extend(hp_files(&root().join("tests/check")));
    inputs.extend(hp_files(&root().join("tests/recursion")));
    inputs.extend(hp_files(&root().join("tests/test")));
    inputs.extend(hp_files(&root().join("tests/run")));
    inputs.extend(hp_files(&root().join("examples")));
    for path in inputs {
        let text = fs::read_to_string(&path).unwrap();
        for (end, _) in text.char_indices() {
            let parsed = parser::parse(&text[..end]);
            if parsed.diagnostics.is_empty() {
                let _ = formatter::format(&text[..end]);
            }
            if let Some(program) = harpia::sema::check(&parsed.program).program {
                let _ = harpia::recursion::report(&program, &SourceFile::new("t.hp", &text[..end]));
            }
        }
    }
}

/// Every program that checks must also produce C (to run and to test) and a recursion report,
/// without panicking.
#[test]
fn checked_programs_emit_c() {
    let mut inputs = hp_files(&root().join("tests/check"));
    inputs.extend(hp_files(&root().join("tests/run")));
    inputs.extend(hp_files(&root().join("tests/test")));
    inputs.extend(hp_files(&root().join("examples")));
    for path in inputs {
        let file = load(&path);
        let _ = driver::compile_to_c(&file);
        let _ = inspect::report(&file, Stage::Recursion);
        if let Ok(program) = driver::check_for(&file, Purpose::Test) {
            let _ = harpia::cgen::emit_tests(&program);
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
