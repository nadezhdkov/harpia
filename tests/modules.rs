//! Programs of several files (`import ./api`): each folder under `tests/modules` that has a `main.hp` is run with
//! the `harpia` binary from inside it, so file names in the output are the ones a user sees, and its output is
//! compared with `expected.out` next to it. The cases that must fail hold the errors.
//!
//! Regenerate the expected files after an intended change with `HARPIA_BLESS=1 cargo test --test modules`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use harpia::driver::{self, WorkDir};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules")
}

fn harpia(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_harpia"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Every folder under `dir` that has a `main.hp`.
fn cases(dir: &Path, found: &mut Vec<PathBuf>) {
    if dir.join("main.hp").is_file() {
        found.push(dir.to_path_buf());
    }
    let mut folders: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();
    for folder in folders {
        cases(&folder, found);
    }
}

#[test]
fn module_programs_match_their_expected_output() {
    if driver::c_compiler().is_none() {
        eprintln!("skipping module tests: no C compiler found");
        return;
    }
    let bless = env::var_os("HARPIA_BLESS").is_some();
    let mut found = Vec::new();
    cases(&root(), &mut found);
    assert!(found.len() >= 8, "found only {} cases", found.len());

    let mut failures = Vec::new();
    for case in found {
        let out = harpia(&case, &["run", "main.hp"]);
        let mut actual = text(&out.stdout);
        let code = out.status.code().unwrap_or(-1);
        if code != 0 || !out.stderr.is_empty() {
            if !actual.is_empty() && !actual.ends_with('\n') {
                actual.push('\n');
            }
            actual.push_str("--- stderr\n");
            actual.push_str(&text(&out.stderr));
            actual.push_str(&format!("--- exit code {code}\n"));
        }
        let expected_path = case.join("expected.out");
        if bless {
            fs::write(&expected_path, &actual).unwrap();
            continue;
        }
        match fs::read_to_string(&expected_path) {
            Ok(expected) if expected == actual => {}
            Ok(expected) => failures.push(format!(
                "{}: output differs\n--- expected\n{expected}--- actual\n{actual}",
                case.display()
            )),
            Err(_) => failures.push(format!(
                "{}: missing expected.out (run with HARPIA_BLESS=1 to create it)",
                case.display()
            )),
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

#[test]
fn tests_in_modules_run_with_their_qualified_names() {
    if driver::c_compiler().is_none() {
        eprintln!("skipping: no C compiler found");
        return;
    }
    let out = harpia(&root().join("scopes"), &["test", "main.hp"]);
    let shown = text(&out.stdout);
    assert!(out.status.success(), "{shown}{}", text(&out.stderr));
    assert!(shown.contains("test root_test ... ok"), "{shown}");
    assert!(shown.contains("test right.right_test ... ok"), "{shown}");
    assert!(shown.contains("2 passed; 0 failed"), "{shown}");
}

#[test]
fn a_project_can_have_modules() {
    if driver::c_compiler().is_none() {
        eprintln!("skipping: no C compiler found");
        return;
    }
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    assert!(harpia(&work.path, &["new", "demo"]).status.success());
    let project = work.path.join("demo");
    fs::create_dir(project.join("greet")).unwrap();
    fs::write(
        project.join("greet").join("hello.hp"),
        "pub fn hello(name: string) -> string = \"hello, {name}\"\n\n@test\nfn says_hello() {\n    assert_eq(hello(\"a\"), \"hello, a\")\n}\n",
    )
    .unwrap();
    fs::write(
        project.join("main.hp"),
        "import ./greet\n\nfn main() {\n    print(greet.hello(\"modules\"))\n}\n",
    )
    .unwrap();

    let run = harpia(&project, &["run"]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert_eq!(text(&run.stdout), "hello, modules\n");

    // From a folder below the project too: the files are found from the project root.
    let deep = project.join("greet");
    let run = harpia(&deep, &["run"]);
    assert!(run.status.success(), "{}", text(&run.stderr));

    let test = harpia(&project, &["test"]);
    assert!(test.status.success(), "{}", text(&test.stderr));
    assert!(
        text(&test.stdout).contains("test greet.says_hello ... ok"),
        "{}",
        text(&test.stdout)
    );

    assert!(harpia(&project, &["build"]).status.success());
    assert!(harpia(&project, &["fmt", "--check"]).status.success());
}

#[test]
fn fmt_does_not_need_the_imports() {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    fs::write(work.path.join("a.hp"), "import ./not_there\nfn main(){}\n").unwrap();
    let out = harpia(&work.path, &["fmt", "a.hp"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        fs::read_to_string(work.path.join("a.hp")).unwrap(),
        "import ./not_there\nfn main() {}\n"
    );
}

#[test]
fn the_checked_program_uses_qualified_names() {
    let out = harpia(&root().join("basic"), &["inspect", "main.hp", "--hir"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let hir = text(&out.stdout);
    assert!(hir.contains("geometry.dist"), "{hir}");
    assert!(hir.contains("util.helper"), "{hir}");
    assert!(hir.contains("text.helper"), "{hir}");
}

#[test]
fn tokens_and_syntax_tree_are_those_of_the_file_itself() {
    let dir = root().join("basic");
    let tokens = harpia(&dir, &["inspect", "main.hp", "--tokens"]);
    assert!(tokens.status.success());
    // The entry file only: nothing from the modules it imports.
    assert!(
        !text(&tokens.stdout).contains("private_fn"),
        "{}",
        text(&tokens.stdout)
    );
    let ast = harpia(&dir, &["inspect", "main.hp", "--ast"]);
    assert!(ast.status.success());
    assert!(
        !text(&ast.stdout).contains("private_fn"),
        "{}",
        text(&ast.stdout)
    );
}

/// Half-typed code is the normal state of a file in an editor: finding the imports, linking and checking must
/// never panic or hang on a prefix of the entry file, whatever imports it still has.
#[test]
fn modules_survive_every_truncation() {
    let mut found = Vec::new();
    cases(&root(), &mut found);
    for case in found {
        let path = case.join("main.hp");
        let text = fs::read_to_string(&path).unwrap();
        for (end, _) in text.char_indices() {
            let loaded =
                harpia::modules::load_text(&path.display().to_string(), text[..end].to_string());
            if loaded.diagnostics.is_empty() {
                let _ = driver::check(&loaded.file);
            }
        }
    }
}
