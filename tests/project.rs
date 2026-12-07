//! The project commands, run through the `harpia` binary in a temporary folder: `new`, `init`, and the commands
//! that work on the project when given no file.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use harpia::driver::{self, WorkDir};

fn harpia(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_harpia"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn work() -> WorkDir {
    WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory")
}

#[test]
fn new_creates_a_project_that_checks_and_is_formatted() {
    let work = work();
    let out = harpia(&work.path, &["new", "hello-app"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let project = work.path.join("hello-app");
    for file in ["harpia.toml", "main.hp", ".gitignore"] {
        assert!(project.join(file).is_file(), "{file} was not created");
    }
    assert!(stderr(&harpia(&project, &["check"])).is_empty());
    let fmt = harpia(&project, &["fmt", "--check"]);
    assert!(fmt.status.success(), "{}{}", stdout(&fmt), stderr(&fmt));
}

#[test]
fn new_refuses_a_bad_name_and_an_existing_folder() {
    let work = work();
    let out = harpia(&work.path, &["new", "My App"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("not a valid package name"));

    fs::create_dir(work.path.join("taken")).unwrap();
    let out = harpia(&work.path, &["new", "taken"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("already exists"));
}

#[test]
fn init_uses_the_folder_name_and_keeps_existing_files() {
    let work = work();
    let folder = work.path.join("tool");
    fs::create_dir(&folder).unwrap();
    fs::write(
        folder.join("main.hp"),
        "fn main() {\n    print(\"mine\")\n}\n",
    )
    .unwrap();

    let out = harpia(&folder, &["init"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let manifest = fs::read_to_string(folder.join("harpia.toml")).unwrap();
    assert!(manifest.contains("name = \"tool\""), "{manifest}");
    assert!(
        fs::read_to_string(folder.join("main.hp"))
            .unwrap()
            .contains("mine")
    );

    let again = harpia(&folder, &["init"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(stderr(&again).contains("already has a harpia.toml"));
}

#[test]
fn init_needs_a_valid_name() {
    let work = work();
    let folder = work.path.join("My Folder");
    fs::create_dir(&folder).unwrap();
    let out = harpia(&folder, &["init"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("--name"));

    let named = harpia(&folder, &["init", "--name", "tool"]);
    assert!(named.status.success(), "{}", stderr(&named));
}

#[test]
fn commands_find_the_project_from_a_subfolder() {
    if driver::c_compiler().is_none() {
        eprintln!("skipping: no C compiler found");
        return;
    }
    let work = work();
    assert!(harpia(&work.path, &["new", "demo"]).status.success());
    let project = work.path.join("demo");
    let deep = project.join("src").join("deep");
    fs::create_dir_all(&deep).unwrap();

    let run = harpia(&deep, &["run"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Hello from demo!\n");

    let build = harpia(&deep, &["build"]);
    assert!(build.status.success(), "{}", stderr(&build));
    let exe = project
        .join("target")
        .join("demo")
        .with_extension(std::env::consts::EXE_EXTENSION);
    assert!(exe.is_file(), "{} was not built", exe.display());
    assert_eq!(
        stdout(&Command::new(&exe).output().unwrap()),
        "Hello from demo!\n"
    );

    let test = harpia(&deep, &["test"]);
    assert!(test.status.success(), "{}", stderr(&test));
    assert!(stdout(&test).contains("0 passed; 0 failed"));
}

#[test]
fn a_named_file_still_works_inside_a_project() {
    let work = work();
    assert!(harpia(&work.path, &["new", "demo"]).status.success());
    let project = work.path.join("demo");
    fs::write(
        project.join("other.hp"),
        "fn main() {\n    let x: int = \"no\"\n}\n",
    )
    .unwrap();
    let out = harpia(&project, &["check", "other.hp"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("E0202"));
}

#[test]
fn without_a_manifest_the_commands_say_so() {
    let work = work();
    for command in ["run", "build", "check", "test", "fmt"] {
        let out = harpia(&work.path, &[command]);
        assert_eq!(out.status.code(), Some(1), "{command}");
        let message = stderr(&out);
        assert!(
            message.contains("there is no `harpia.toml`"),
            "{command}: {message}"
        );
        assert!(message.contains("harpia new"), "{command}: {message}");
    }
}

#[test]
fn a_bad_manifest_is_reported_with_its_code() {
    let work = work();
    fs::write(
        work.path.join("harpia.toml"),
        "[package]\nname = \"Bad Name\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let out = harpia(&work.path, &["check"]);
    assert_eq!(out.status.code(), Some(1));
    let message = stderr(&out);
    assert!(message.contains("error[E0302]"), "{message}");
    assert!(message.contains("harpia.toml:2:8"), "{message}");
}

#[test]
fn a_project_without_an_entry_file_says_so() {
    let work = work();
    fs::write(
        work.path.join("harpia.toml"),
        "[package]\nname = \"empty\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let out = harpia(&work.path, &["check"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("has no `main.hp`"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn fmt_formats_the_whole_project_and_leaves_the_output_folder_alone() {
    let work = work();
    assert!(harpia(&work.path, &["new", "demo"]).status.success());
    let project = work.path.join("demo");
    fs::create_dir_all(project.join("lib")).unwrap();
    fs::create_dir_all(project.join("target")).unwrap();
    let messy = "fn   helper( ){\nprint(  1 )\n}\n";
    fs::write(project.join("lib").join("util.hp"), messy).unwrap();
    fs::write(project.join("target").join("generated.hp"), messy).unwrap();

    let check = harpia(&project, &["fmt", "--check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(
        stdout(&check).contains("util.hp: not formatted"),
        "{}",
        stdout(&check)
    );
    assert!(
        !stdout(&check).contains("generated.hp"),
        "{}",
        stdout(&check)
    );

    assert!(harpia(&project, &["fmt"]).status.success());
    assert_eq!(
        fs::read_to_string(project.join("lib").join("util.hp")).unwrap(),
        "fn helper() {\n    print(1)\n}\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("target").join("generated.hp")).unwrap(),
        messy
    );
    assert!(harpia(&project, &["fmt", "--check"]).status.success());
}

#[test]
fn fmt_takes_folders() {
    let work = work();
    fs::create_dir_all(work.path.join("a").join("b")).unwrap();
    fs::write(work.path.join("a").join("b").join("x.hp"), "fn f(){}\n").unwrap();
    let out = harpia(&work.path, &["fmt", "a"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        fs::read_to_string(work.path.join("a").join("b").join("x.hp")).unwrap(),
        "fn f() {}\n"
    );
}
