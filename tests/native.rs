//! Programs that call C (`extern "c" fn`): the libraries a project links, and the C that is generated.
//!
//! The C functions of the C library and the maths library are covered by the golden tests (`tests/run/extern_c.wh`);
//! here the C library is one of the project's own, built by the C compiler of the machine.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use whope::driver::{self, WorkDir};

fn whope(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_whope"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn command_exists(name: &str) -> bool {
    Command::new(name).arg("--version").output().is_ok()
}

const GREET_C: &str = "#include <stddef.h>\n\
int greet_add(int a, int b) { return a + b; }\n\
const char *greet_name(void) { return \"native\"; }\n\
size_t greet_count(const char *text, char c) { size_t n = 0; for (; *text; text++) if (*text == c) n++; return n; }\n";

const MAIN_WH: &str = "extern \"c\" fn greet_add(a: c_int, b: c_int) -> c_int\n\
extern \"c\" fn greet_name() -> *c_char\n\
extern \"c\" fn greet_count(text: *c_char, c: c_char) -> c_size\n\
\n\
fn main() {\n\
    unsafe {\n\
        print(int(greet_add(2, 3)))\n\
        print(c_string(greet_name()))\n\
        print(int(greet_count(\"banana\", 97)))\n\
    }\n\
}\n";

/// A project with a static library of its own in `vendor/`. `None` when the machine cannot build one.
fn project_with_library(manifest_link: &str) -> Option<(WorkDir, PathBuf)> {
    let cc = driver::c_compiler()?;
    if cfg!(windows) || !command_exists("ar") {
        return None;
    }
    let work = WorkDir::new().ok()?;
    let root = work.path.join("native");
    fs::create_dir_all(root.join("vendor")).unwrap();
    fs::write(root.join("vendor").join("greet.c"), GREET_C).unwrap();
    let object = root.join("vendor").join("greet.o");
    let compiled = Command::new(&cc)
        .args(["-c", "-o"])
        .arg(&object)
        .arg(root.join("vendor").join("greet.c"))
        .output()
        .ok()?;
    assert!(compiled.status.success(), "{}", text(&compiled.stderr));
    let archived = Command::new("ar")
        .arg("rcs")
        .arg(root.join("vendor").join("libgreet.a"))
        .arg(&object)
        .output()
        .ok()?;
    assert!(archived.status.success(), "{}", text(&archived.stderr));
    fs::write(
        root.join("whope.toml"),
        format!("[package]\nname = \"native\"\nversion = \"0.1.0\"\n\n{manifest_link}"),
    )
    .unwrap();
    fs::write(root.join("main.wh"), MAIN_WH).unwrap();
    Some((work, root))
}

#[test]
fn a_project_links_a_library_of_its_own() {
    let Some((_work, root)) =
        project_with_library("[link]\nlibs = [\"greet\"]\npaths = [\"vendor\"]\n")
    else {
        eprintln!("skipping: no C compiler or `ar`, or Windows");
        return;
    };
    let run = whope(&root, &["run"]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert_eq!(text(&run.stdout), "5\nnative\n3\n");

    // From a folder below the project, the library is found from the project's root.
    fs::create_dir_all(root.join("src")).unwrap();
    let run = whope(&root.join("src"), &["run"]);
    assert!(run.status.success(), "{}", text(&run.stderr));

    let build = whope(&root, &["build"]);
    assert!(build.status.success(), "{}", text(&build.stderr));
    let exe = root.join("target").join("native");
    let ran = Command::new(exe).output().unwrap();
    assert_eq!(text(&ran.stdout), "5\nnative\n3\n");
}

#[test]
fn a_file_outside_a_project_takes_its_libraries_from_the_environment() {
    let Some((_work, root)) = project_with_library("") else {
        eprintln!("skipping: no C compiler or `ar`, or Windows");
        return;
    };
    // Without the library the link fails, and says where libraries are asked for.
    let lonely = root.join("vendor").join("lonely.wh");
    fs::write(&lonely, MAIN_WH).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_whope"))
        .args(["run", "lonely.wh"])
        .current_dir(root.join("vendor"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("[link]"),
        "{}",
        text(&out.stderr)
    );

    // The manifest of the project above applies to it, so use a copy outside the project.
    let outside = WorkDir::new().ok().unwrap();
    fs::write(outside.path.join("lonely.wh"), MAIN_WH).unwrap();
    let libs = root.join("vendor").display().to_string();
    let out = Command::new(env!("CARGO_BIN_EXE_whope"))
        .args(["run", "lonely.wh"])
        .current_dir(&outside.path)
        .env("WHOPE_LDFLAGS", format!("-L{libs} -lgreet"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "5\nnative\n3\n");
}

#[test]
fn a_missing_library_says_where_libraries_are_asked_for() {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    let root = work.path.join("demo");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("whope.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[link]\nlibs = [\"whope_no_such_library\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("main.wh"),
        "extern \"c\" fn abs(n: c_int) -> c_int\n\nfn main() {\n    unsafe {\n        print(int(abs(-1)))\n    }\n}\n",
    )
    .unwrap();
    if driver::c_compiler().is_none() {
        return;
    }
    let out = whope(&root, &["run"]);
    assert!(!out.status.success());
    let message = text(&out.stderr);
    assert!(message.contains("[link]"), "{message}");
    assert!(message.contains("whope_no_such_library"), "{message}");
}

#[test]
fn the_generated_c_has_a_unit_for_the_c_functions() {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    fs::write(
        work.path.join("a.wh"),
        "extern \"c\" fn abs(n: c_int) -> c_int\nextern \"c\" fn getenv(name: *c_char) -> *c_char\n\nfn main() {\n    unsafe {\n        print(int(abs(-1)))\n        print(is_null(getenv(\"A\")))\n    }\n}\n",
    )
    .unwrap();
    let out = whope(&work.path, &["inspect", "a.wh", "--emit-c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let c = text(&out.stdout);
    // The C functions are declared as the program wrote them, in the unit that includes no system header...
    assert!(
        c.starts_with("#ifdef WHOPE_EXTERN_UNIT\n"),
        "{}",
        &c[..200.min(c.len())]
    );
    assert!(c.contains("extern int abs(int);"), "{c}");
    assert!(c.contains("extern char * getenv(char *);"), "{c}");
    assert!(
        c.contains("int wh_fn_abs(int p0) { return abs(p0); }"),
        "{c}"
    );
    // ...and the program calls the wrappers, whose names clash with nothing.
    assert!(c.contains("wh_fn_abs(("), "{c}");
    // A string lent to C is a counted copy, released when the statement ends.
    assert!(c.contains("wh_lend_cstr(WH_STR(\"A\"))"), "{c}");

    // A program that calls no C has no such unit.
    fs::write(work.path.join("b.wh"), "fn main() {\n    print(1)\n}\n").unwrap();
    let out = whope(&work.path, &["inspect", "b.wh", "--emit-c"]);
    assert!(!text(&out.stdout).contains("WHOPE_EXTERN_UNIT"));
}

#[test]
fn the_tools_know_extern_functions() {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    let source = "extern \"c\" fn abs(n: c_int) -> c_int\n\nfn main() {\n    unsafe {\n        print(int(abs(-1)))\n    }\n}\n";
    fs::write(work.path.join("a.wh"), source).unwrap();
    // `whope fmt --check` accepts it, and `whope check` needs no C compiler.
    assert!(
        whope(&work.path, &["fmt", "--check", "a.wh"])
            .status
            .success()
    );
    assert!(whope(&work.path, &["check", "a.wh"]).status.success());
    let hir = whope(&work.path, &["inspect", "a.wh", "--hir"]);
    assert!(hir.status.success(), "{}", text(&hir.stderr));
}
