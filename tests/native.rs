//! Programs that call C (`extern "c" fn`): the libraries a project links, and the C that is generated.
//!
//! The C functions of the C library and the maths library are covered by the golden tests (`tests/run/extern_c.hp`);
//! here the C library is one of the project's own, built by the C compiler of the machine.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use harpia::driver::{self, WorkDir};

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

/// The flags the library was built with (`$HARPIA_CFLAGS`, the sanitizers in CI): the C program that uses it needs
/// them to link.
fn cflags() -> Vec<String> {
    std::env::var("HARPIA_CFLAGS")
        .map(|flags| flags.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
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
        root.join("harpia.toml"),
        format!("[package]\nname = \"native\"\nversion = \"0.1.0\"\n\n{manifest_link}"),
    )
    .unwrap();
    fs::write(root.join("main.hp"), MAIN_WH).unwrap();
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
    let run = harpia(&root, &["run"]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert_eq!(text(&run.stdout), "5\nnative\n3\n");

    // From a folder below the project, the library is found from the project's root.
    fs::create_dir_all(root.join("src")).unwrap();
    let run = harpia(&root.join("src"), &["run"]);
    assert!(run.status.success(), "{}", text(&run.stderr));

    let build = harpia(&root, &["build"]);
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
    let lonely = root.join("vendor").join("lonely.hp");
    fs::write(&lonely, MAIN_WH).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_harpia"))
        .args(["run", "lonely.hp"])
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
    fs::write(outside.path.join("lonely.hp"), MAIN_WH).unwrap();
    let libs = root.join("vendor").display().to_string();
    let out = Command::new(env!("CARGO_BIN_EXE_harpia"))
        .args(["run", "lonely.hp"])
        .current_dir(&outside.path)
        .env("HARPIA_LDFLAGS", format!("-L{libs} -lgreet"))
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
        root.join("harpia.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[link]\nlibs = [\"harpia_no_such_library\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("main.hp"),
        "extern \"c\" fn abs(n: c_int) -> c_int\n\nfn main() {\n    unsafe {\n        print(int(abs(-1)))\n    }\n}\n",
    )
    .unwrap();
    if driver::c_compiler().is_none() {
        return;
    }
    let out = harpia(&root, &["run"]);
    assert!(!out.status.success());
    let message = text(&out.stderr);
    assert!(message.contains("[link]"), "{message}");
    assert!(message.contains("harpia_no_such_library"), "{message}");
}

#[test]
fn the_generated_c_has_a_unit_for_the_c_functions() {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    fs::write(
        work.path.join("a.hp"),
        "extern \"c\" fn abs(n: c_int) -> c_int\nextern \"c\" fn getenv(name: *c_char) -> *c_char\n\nfn main() {\n    unsafe {\n        print(int(abs(-1)))\n        print(is_null(getenv(\"A\")))\n    }\n}\n",
    )
    .unwrap();
    let out = harpia(&work.path, &["inspect", "a.hp", "--emit-c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let c = text(&out.stdout);
    // The C functions are declared as the program wrote them, in the unit that includes no system header...
    assert!(
        c.starts_with("#ifdef HARPIA_EXTERN_UNIT\n"),
        "{}",
        &c[..200.min(c.len())]
    );
    assert!(c.contains("extern int abs(int);"), "{c}");
    assert!(c.contains("extern char * getenv(char *);"), "{c}");
    assert!(
        c.contains("int hp_fn_abs(int p0) { return abs(p0); }"),
        "{c}"
    );
    // ...and the program calls the wrappers, whose names clash with nothing.
    assert!(c.contains("hp_fn_abs(("), "{c}");
    // A string lent to C is a counted copy, released when the statement ends.
    assert!(c.contains("hp_lend_cstr(HP_STR(\"A\"))"), "{c}");

    // A program that calls no C has no such unit.
    fs::write(work.path.join("b.hp"), "fn main() {\n    print(1)\n}\n").unwrap();
    let out = harpia(&work.path, &["inspect", "b.hp", "--emit-c"]);
    assert!(!text(&out.stdout).contains("HARPIA_EXTERN_UNIT"));
}

#[test]
fn the_tools_know_extern_functions() {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    let source = "extern \"c\" fn abs(n: c_int) -> c_int\n\nfn main() {\n    unsafe {\n        print(int(abs(-1)))\n    }\n}\n";
    fs::write(work.path.join("a.hp"), source).unwrap();
    // `harpia fmt --check` accepts it, and `harpia check` needs no C compiler.
    assert!(
        harpia(&work.path, &["fmt", "--check", "a.hp"])
            .status
            .success()
    );
    assert!(harpia(&work.path, &["check", "a.hp"]).status.success());
    let hir = harpia(&work.path, &["inspect", "a.hp", "--hir"]);
    assert!(hir.status.success(), "{}", text(&hir.stderr));
}

// ---- Exporting (phase 8b): Harpia functions that C calls ----

const API_WH: &str = "// A library for C.\n\
extern \"c\" fn api_add(a: c_int, b: c_int) -> c_int {\n\
    return c_int(int(a) + int(b))\n\
}\n\
\n\
extern \"c\" fn api_greet(name: *c_char) -> *c_char {\n\
    unsafe {\n\
        return c_new_string(\"hello, {c_string(name)}!\")\n\
    }\n\
}\n\
\n\
extern \"c\" fn api_words(text: *c_char) -> c_size {\n\
    unsafe {\n\
        return c_size(c_string(text).split(\" \").len)\n\
    }\n\
}\n";

const USE_C: &str = "#include <stdio.h>\n\
#include \"api.h\"\n\
int main(void) {\n\
    printf(\"%d\\n\", api_add(2, 3));\n\
    char *s = api_greet(\"C\");\n\
    printf(\"%s\\n\", s);\n\
    harpia_free(s);\n\
    printf(\"%zu\\n\", api_words(\"a b c d\"));\n\
    return 0;\n\
}\n";

/// A folder with `api.hp` and the C program that uses it.
fn export_folder() -> (WorkDir, PathBuf) {
    let work = WorkDir::new().ok().unwrap();
    let dir = work.path.join("lib");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("api.hp"), API_WH).unwrap();
    fs::write(dir.join("use.c"), USE_C).unwrap();
    (work, dir)
}

#[test]
fn a_library_is_built_with_its_header_and_called_from_c() {
    if cfg!(windows) || driver::c_compiler().is_none() || !command_exists("ar") {
        return;
    }
    let cc = driver::c_compiler().unwrap();
    let (_work, dir) = export_folder();

    // Static: the library, the header, and nothing else is needed but the C and maths libraries.
    let built = harpia(&dir, &["build", "--lib", "api.hp"]);
    assert!(built.status.success(), "{}", text(&built.stderr));
    assert!(dir.join("libapi.a").exists());
    let header = fs::read_to_string(dir.join("api.h")).unwrap();
    for line in [
        "int api_add(int a, int b);",
        "char * api_greet(char * name);",
        "size_t api_words(char * text);",
        "void harpia_free(void *pointer);",
        "#ifndef HARPIA_API_H",
        "extern \"C\" {",
    ] {
        assert!(header.contains(line), "missing `{line}` in\n{header}");
    }
    let linked = Command::new(&cc)
        .args(["use.c", "-o", "use_static", "libapi.a", "-lm"])
        .args(cflags())
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(linked.status.success(), "{}", text(&linked.stderr));
    let ran = Command::new(dir.join("use_static"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(text(&ran.stdout), "5\nhello, C!\n4\n");

    // Shared.
    let shared = harpia(&dir, &["build", "--lib", "--shared", "api.hp"]);
    assert!(shared.status.success(), "{}", text(&shared.stderr));
    let name = driver::LibKind::Shared.file_name("api");
    assert!(dir.join(&name).exists(), "no {name}");
    let linked = Command::new(&cc)
        .args(["use.c", "-o", "use_shared", "-L.", "-lapi", "-Wl,-rpath,."])
        .args(cflags())
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(linked.status.success(), "{}", text(&linked.stderr));
    let ran = Command::new(dir.join("use_shared"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(text(&ran.stdout), "5\nhello, C!\n4\n");
}

#[test]
fn a_project_builds_its_library_into_target() {
    if cfg!(windows) || driver::c_compiler().is_none() || !command_exists("ar") {
        return;
    }
    let work = WorkDir::new().ok().unwrap();
    let root = work.path.join("mylib");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("harpia.toml"),
        "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(root.join("main.hp"), API_WH).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    let built = harpia(&root.join("src"), &["build", "--lib"]);
    assert!(built.status.success(), "{}", text(&built.stderr));
    assert!(root.join("target").join("libmylib.a").exists());
    let header = fs::read_to_string(root.join("target").join("mylib.h")).unwrap();
    assert!(header.contains("#ifndef HARPIA_MYLIB_H"), "{header}");
}

#[test]
fn a_library_must_export_something() {
    let work = WorkDir::new().ok().unwrap();
    fs::write(work.path.join("empty.hp"), "fn main() { print(1) }\n").unwrap();
    let built = harpia(&work.path, &["build", "--lib", "empty.hp"]);
    assert!(!built.status.success());
    let stderr = text(&built.stderr);
    assert!(stderr.contains("E0314"), "{stderr}");
    assert!(stderr.contains("exports nothing"), "{stderr}");
}

#[test]
fn a_library_has_no_main_to_run() {
    let work = WorkDir::new().ok().unwrap();
    fs::write(work.path.join("api.hp"), API_WH).unwrap();
    // It checks: the file is a library.
    let checked = harpia(&work.path, &["check", "api.hp"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    // It does not run, and the error says what to do.
    let run = harpia(&work.path, &["run", "api.hp"]);
    assert!(!run.status.success());
    let stderr = text(&run.stderr);
    assert!(stderr.contains("E0212"), "{stderr}");
    assert!(stderr.contains("harpia build --lib"), "{stderr}");
}

#[test]
fn the_library_flags_need_a_library() {
    let work = WorkDir::new().ok().unwrap();
    fs::write(work.path.join("api.hp"), API_WH).unwrap();
    let built = harpia(&work.path, &["build", "--shared", "api.hp"]);
    assert_eq!(built.status.code(), Some(2));
    assert!(text(&built.stderr).contains("go with `--lib`"));
}

#[test]
fn the_exports_are_in_the_unit_without_system_headers() {
    let work = WorkDir::new().ok().unwrap();
    fs::write(
        work.path.join("api.hp"),
        format!("{API_WH}\nfn main() {{}}\n"),
    )
    .unwrap();
    let out = harpia(&work.path, &["inspect", "api.hp", "--emit-c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let c = text(&out.stdout);
    let unit = c.split("#else").next().unwrap();
    assert!(unit.starts_with("#ifdef HARPIA_EXTERN_UNIT"), "{unit}");
    assert!(
        unit.contains(
            "int api_add(int p0, int p1) { hp_lib_ready(); return hp_fn_api_add(p0, p1); }"
        )
    );
    assert!(unit.contains("void harpia_free(void *p) { free(p); }"));
    assert!(!unit.contains("#include <stdio.h>"), "{unit}");
}

// ---- Secrets (S1): the memory of a secret is overwritten when it is freed ----

/// A C program that includes the runtime with a `free` that looks at what it frees.
const WIPE_C: &str = r#"
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include <stdio.h>
#include <stdlib.h>
static void spy_free(void *p);
#define free(p) spy_free(p)
#include "harpia_rt.h"
#undef free
static int secrets_freed = 0, secrets_clean = 0, plain_freed = 0;
static void spy_free(void *p) {
    hp_hdr *h = p;
    if (h->wipe) {
        const unsigned char *data = (const unsigned char *)(h + 1);
        int clean = 1;
        for (int64_t i = 0; i < h->wipe; i++) if (data[i] != 0) clean = 0;
        secrets_freed++;
        secrets_clean += clean;
    } else {
        plain_freed++;
    }
    free(p);
}
int main(void) {
    /* One owner: wiped when released. */
    hp_str a = hp_secrets_wrap(HP_STR("hunter2"));
    hp_str_release(a);
    /* Two owners: nothing is freed, nor wiped, until the last lets go. */
    hp_str b = hp_secrets_wrap(HP_STR("another secret"));
    hp_str_retain(b);
    hp_str_release(b);
    printf("after one release: %d\n", secrets_freed);
    hp_str_release(b);
    /* An ordinary string is not touched. */
    hp_str c = hp_str_new(5);
    hp_str_release(c);
    /* Equal lengths take the compare path; different lengths are not equal. */
    hp_str x = hp_secrets_wrap(HP_STR("abc")), y = hp_secrets_wrap(HP_STR("abd"));
    printf("equal: %d %d %d\n", hp_secrets_equal(x, x), hp_secrets_equal(x, y), hp_secrets_equal(x, HP_STR("ab")));
    hp_str_release(x);
    hp_str_release(y);
    printf("secrets freed %d, clean %d, plain %d\n", secrets_freed, secrets_clean, plain_freed);
    return 0;
}
"#;

#[test]
fn the_memory_of_a_secret_is_overwritten_when_it_is_freed() {
    let Some(cc) = driver::c_compiler() else {
        return;
    };
    let work = WorkDir::new().ok().unwrap();
    fs::write(work.path.join("wipe.c"), WIPE_C).unwrap();
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/runtime");
    let exe = work
        .path
        .join(format!("wipe{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(&cc)
        .args(["-std=c11", "-w", "-I"])
        .arg(&runtime)
        .arg("-o")
        .arg(&exe)
        .arg(work.path.join("wipe.c"))
        .args(cflags())
        .arg("-lm")
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", text(&built.stderr));
    let ran = Command::new(&exe).output().unwrap();
    assert!(ran.status.success(), "{}", text(&ran.stderr));
    // `printf` in text mode ends lines with `\r\n` on Windows.
    assert_eq!(
        text(&ran.stdout).replace("\r\n", "\n"),
        "after one release: 1\nequal: 1 0 0\nsecrets freed 4, clean 4, plain 1\n"
    );
}

#[test]
fn a_program_reads_its_arguments_with_std_env() {
    let work = WorkDir::new().ok().unwrap();
    let file = work.path.join("args.hp");
    fs::write(
        &file,
        "import std.env\n\nfn main() {\n    print(env.args().len, env.args())\n}\n",
    )
    .unwrap();
    let run = harpia(&work.path, &["run", "args.hp", "one", "two words"]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert_eq!(text(&run.stdout), "2 [\"one\", \"two words\"]\n");
    let none = harpia(&work.path, &["run", "args.hp"]);
    assert_eq!(text(&none.stdout), "0 []\n");
}
