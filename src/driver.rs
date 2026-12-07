//! The compile pipeline and the C compiler call behind `harpia build` and `harpia run`.

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::cgen;
use crate::diagnostic::Diagnostic;
use crate::hir;
use crate::modules;
use crate::project::{Link, Project};
use crate::sema::{self, Purpose};
use crate::span::SourceFile;

/// Parses and checks a file. Stops after parsing when the syntax has errors,
/// so type errors are not reported about code the parser had to guess.
pub fn check(file: &SourceFile) -> Result<hir::Program, Vec<Diagnostic>> {
    check_for(file, Purpose::Run)
}

/// `check` for a purpose: to run from `main`, or to run the `@test` functions.
pub fn check_for(file: &SourceFile, purpose: Purpose) -> Result<hir::Program, Vec<Diagnostic>> {
    // For a program of several files this also rewrites the names of the modules (see `modules`).
    let program = modules::link(file)?;
    let checked = sema::check_for(&program, Some(file), purpose);
    match checked.program {
        Some(program) if checked.diagnostics.is_empty() => Ok(program),
        _ => Err(checked.diagnostics),
    }
}

/// The whole program as C source.
pub fn compile_to_c(file: &SourceFile) -> Result<String, Vec<Diagnostic>> {
    check(file).map(|program| cgen::emit(&program))
}

pub enum BuildError {
    /// Errors in the Harpia program.
    Program(Vec<Diagnostic>),
    /// No C compiler could be started, or it rejected the generated C.
    CCompiler(String),
}

/// What `harpia build --lib` makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibKind {
    /// `libname.a`
    Static,
    /// `libname.so`, `libname.dylib` or `name.dll`
    Shared,
}

impl LibKind {
    /// The file name of a library called `name`.
    pub fn file_name(self, name: &str) -> String {
        match (self, cfg!(windows), cfg!(target_os = "macos")) {
            (LibKind::Static, ..) => format!("lib{name}.a"),
            (LibKind::Shared, true, _) => format!("{name}.dll"),
            (LibKind::Shared, false, true) => format!("lib{name}.dylib"),
            (LibKind::Shared, false, false) => format!("lib{name}.so"),
        }
    }
}

/// Builds the functions `file` exports (`extern "c" fn` with a body) into a library at `library`, and the C header
/// that declares them at `header`.
pub fn build_library(
    file: &SourceFile,
    kind: LibKind,
    library: &Path,
    header: &Path,
) -> Result<(), BuildError> {
    let program = check_for(file, Purpose::Library).map_err(BuildError::Program)?;
    let name = header
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "harpia".into());
    fs::write(header, cgen::header(&program, &name)).map_err(|err| {
        BuildError::CCompiler(format!("cannot write {}: {err}", header.display()))
    })?;
    build_library_c(
        &cgen::emit_library(&program),
        kind,
        library,
        &link_for(file),
    )
}

fn build_library_c(
    c_source: &str,
    kind: LibKind,
    library: &Path,
    link: &Link,
) -> Result<(), BuildError> {
    let cc = c_compiler().ok_or_else(|| {
        BuildError::CCompiler(
            "no C compiler found; install clang or gcc, or point HARPIA_CC at one".into(),
        )
    })?;
    let work = WorkDir::new()?;
    let c_path = work.path.join("main.c");
    fs::write(&c_path, c_source).map_err(|err| {
        BuildError::CCompiler(format!("cannot write {}: {err}", c_path.display()))
    })?;
    let cflags: Vec<String> = env::var("HARPIA_CFLAGS")
        .map(|flags| flags.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let run = |command: &mut Command, what: &str| -> Result<(), BuildError> {
        let result = command
            .output()
            .map_err(|err| BuildError::CCompiler(format!("cannot run `{what}`: {err}")))?;
        if !result.status.success() {
            return Err(BuildError::CCompiler(format!(
                "`{what}` failed\n{}",
                String::from_utf8_lossy(&result.stderr).trim_end()
            )));
        }
        Ok(())
    };

    // Position independent code, so the static library can also be linked into a shared one.
    let mut objects = Vec::new();
    for (object, define) in [("main.o", None), ("c_side.o", Some("-DHARPIA_EXTERN_UNIT"))] {
        let object = work.path.join(object);
        let mut command = Command::new(&cc);
        command.args(["-std=c11", "-O2", "-w"]);
        if !cfg!(windows) {
            command.arg("-fPIC");
        }
        if let Some(define) = define {
            command.arg(define);
        }
        command
            .arg("-c")
            .arg("-o")
            .arg(&object)
            .arg(&c_path)
            .args(&cflags);
        run(&mut command, &cc)?;
        objects.push(object);
    }

    if let Some(parent) = library.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|err| {
            BuildError::CCompiler(format!("cannot create {}: {err}", parent.display()))
        })?;
    }
    match kind {
        LibKind::Static => {
            let ar = env::var("HARPIA_AR").unwrap_or_else(|_| "ar".into());
            // `ar rcs` adds to an archive that is there: start from nothing.
            let _ = fs::remove_file(library);
            run(
                Command::new(&ar).arg("rcs").arg(library).args(&objects),
                &ar,
            )
        }
        LibKind::Shared => {
            let mut command = Command::new(&cc);
            command
                .arg("-shared")
                .arg("-o")
                .arg(library)
                .args(&objects)
                .args(&cflags);
            for path in &link.paths {
                command.arg(format!("-L{path}"));
            }
            for lib in &link.libs {
                command.arg(format!("-l{lib}"));
            }
            if let Ok(flags) = env::var("HARPIA_LDFLAGS") {
                command.args(flags.split_whitespace());
            }
            if !cfg!(windows) {
                command.arg("-lm");
            }
            run(&mut command, &cc)
        }
    }
}

/// The C compiler: `$HARPIA_CC`, else `$CC`, else the first of cc, clang, gcc found.
pub fn c_compiler() -> Option<String> {
    for var in ["HARPIA_CC", "CC"] {
        if let Ok(cc) = env::var(var)
            && !cc.trim().is_empty()
        {
            return Some(cc);
        }
    }
    ["cc", "clang", "gcc"]
        .into_iter()
        .map(String::from)
        .find(|cc| {
            Command::new(cc)
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
        })
}

/// Compiles `file` to a native executable at `output`.
pub fn build(file: &SourceFile, output: &Path) -> Result<(), BuildError> {
    let c_source = compile_to_c(file).map_err(BuildError::Program)?;
    build_c(&c_source, output, &link_for(file))
}

/// The C libraries a file's project asks for: those of the `[link]` table of the project it is in, if any.
fn link_for(file: &SourceFile) -> Link {
    let folder = Path::new(&file.name)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match Project::find(folder) {
        Ok(project) => project.link(),
        Err(_) => Link::default(),
    }
}

/// Compiles generated C to a native executable at `output`.
fn build_c(c_source: &str, output: &Path, link: &Link) -> Result<(), BuildError> {
    let cc = c_compiler().ok_or_else(|| {
        BuildError::CCompiler(
            "no C compiler found; install clang or gcc, or point HARPIA_CC at one".into(),
        )
    })?;

    let work = WorkDir::new()?;
    let c_path = work.path.join("main.c");
    fs::write(&c_path, c_source).map_err(|err| {
        BuildError::CCompiler(format!("cannot write {}: {err}", c_path.display()))
    })?;

    // Extra flags for the C compiler, such as sanitizers: `HARPIA_CFLAGS="-fsanitize=address"`.
    let cflags: Vec<String> = env::var("HARPIA_CFLAGS")
        .map(|flags| flags.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let run = |command: &mut Command, what: &str| -> Result<(), BuildError> {
        let result = command
            .output()
            .map_err(|err| BuildError::CCompiler(format!("cannot run `{cc}`: {err}")))?;
        if !result.status.success() {
            return Err(BuildError::CCompiler(format!(
                "{what}\n{}",
                String::from_utf8_lossy(&result.stderr).trim_end()
            )));
        }
        Ok(())
    };

    // The C functions of `extern "c"` are in a unit of their own (see `cgen::with_extern_unit`): the same file,
    // compiled with `HARPIA_EXTERN_UNIT`.
    let extern_object = work.path.join("extern.o");
    let has_extern = c_source.contains("HARPIA_EXTERN_UNIT");
    if has_extern {
        run(
            Command::new(&cc)
                .args(["-std=c11", "-O2", "-w", "-DHARPIA_EXTERN_UNIT", "-c", "-o"])
                .arg(&extern_object)
                .arg(&c_path)
                .args(&cflags),
            &format!("the C compiler `{cc}` rejected the declarations of the `extern` functions"),
        )?;
    }

    let mut command = Command::new(&cc);
    command
        .args(["-std=c11", "-O2", "-w", "-o"])
        .arg(output)
        .arg(&c_path);
    if has_extern {
        command.arg(&extern_object);
    }
    command.args(&cflags);
    for path in &link.paths {
        command.arg(format!("-L{path}"));
    }
    for lib in &link.libs {
        command.arg(format!("-l{lib}"));
    }
    // More linker flags, for a file that is not in a project: `HARPIA_LDFLAGS="-L/opt/lib -lfoo"`.
    if let Ok(flags) = env::var("HARPIA_LDFLAGS") {
        command.args(flags.split_whitespace());
    }
    // The maths library is separate on Unix; on Windows it is part of the C runtime.
    if !cfg!(windows) {
        command.arg("-lm");
    }
    let message = format!(
        "the C compiler `{cc}` could not compile or link the generated code; if the program calls C functions, check \
         the libraries it asks for (`[link]` in harpia.toml, or $HARPIA_LDFLAGS); otherwise this is a bug in harpia."
    );
    run(&mut command, &message)
}

/// How one `@test` function ended.
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    /// What the test printed, then its error output; kept only when it failed.
    pub output: String,
}

/// The tests of a file that `harpia test` ran, and how many the filter left out.
pub struct TestRun {
    pub outcomes: Vec<TestOutcome>,
    pub filtered_out: usize,
}

impl TestRun {
    pub fn passed(&self) -> bool {
        self.outcomes.iter().all(|o| o.passed)
    }

    /// The report `harpia test` prints.
    pub fn report(&self) -> String {
        let count = self.outcomes.len();
        let mut out = format!(
            "running {count} test{}\n",
            if count == 1 { "" } else { "s" }
        );
        for outcome in &self.outcomes {
            let status = if outcome.passed { "ok" } else { "FAILED" };
            out.push_str(&format!("test {} ... {status}\n", outcome.name));
        }
        let failed: Vec<&TestOutcome> = self.outcomes.iter().filter(|o| !o.passed).collect();
        if !failed.is_empty() {
            out.push_str("\nfailures:\n");
            for outcome in &failed {
                out.push_str(&format!("\n---- {}\n{}", outcome.name, outcome.output));
                if !outcome.output.is_empty() && !outcome.output.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        out.push_str(&format!(
            "\ntest result: {}. {} passed; {} failed; {} filtered out\n",
            if failed.is_empty() { "ok" } else { "FAILED" },
            count - failed.len(),
            failed.len(),
            self.filtered_out
        ));
        out
    }
}

/// How long one test may run before `harpia test` stops it, unless told otherwise.
pub const DEFAULT_TEST_TIMEOUT: Duration = Duration::from_secs(60);

/// What a process left behind: how it ended (`None` when it was killed for running too long) and what
/// it printed.
struct Finished {
    status: Option<ExitStatus>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Runs `command` to the end, or kills it after `timeout` (never, when `None`).
fn run_limited(mut command: Command, timeout: Option<Duration>) -> std::io::Result<Finished> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read both pipes while waiting, or a test that prints a lot would block on a full pipe.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );

    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if timeout.is_some_and(|limit| start.elapsed() >= limit) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    Ok(Finished {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Builds the `@test` functions of `file` into one executable and runs each in a
/// process of its own, in `dir` (the current directory when `None`). Only tests
/// whose name contains `filter` run. A test still running after `timeout` is
/// stopped and fails (`None`: no limit).
pub fn run_tests(
    file: &SourceFile,
    filter: Option<&str>,
    dir: Option<&Path>,
    timeout: Option<Duration>,
) -> Result<TestRun, BuildError> {
    let program = check_for(file, Purpose::Test).map_err(BuildError::Program)?;
    let work = WorkDir::new()?;
    let exe = work
        .path
        .join("tests")
        .with_extension(env::consts::EXE_EXTENSION);
    build_c(&cgen::emit_tests(&program), &exe, &link_for(file))?;

    let mut outcomes = Vec::new();
    let mut filtered_out = 0;
    for (index, test) in program.tests.iter().enumerate() {
        if filter.is_some_and(|f| !test.name.contains(f)) {
            filtered_out += 1;
            continue;
        }
        let mut command = Command::new(&exe);
        command.arg(index.to_string()).stdin(Stdio::null());
        if let Some(dir) = dir {
            command.current_dir(dir);
        }
        let result = run_limited(command, timeout).map_err(|err| {
            BuildError::CCompiler(format!("cannot run the tests of {}: {err}", file.name))
        })?;
        let passed = result.status.is_some_and(|s| s.success());
        let mut output = String::new();
        if !passed {
            output.push_str(&String::from_utf8_lossy(&result.stdout));
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&String::from_utf8_lossy(&result.stderr));
            match result.status {
                None => output.push_str(&format!(
                    "timed out after {}s\n",
                    timeout.map_or(0.0, |t| t.as_secs_f64())
                )),
                Some(status) => match status.code() {
                    Some(101) | Some(1) => {}
                    Some(code) => output.push_str(&format!("exit code {code}\n")),
                    None => output.push_str("stopped by a signal\n"),
                },
            }
        }
        outcomes.push(TestOutcome {
            name: test.name.clone(),
            passed,
            output,
        });
    }
    Ok(TestRun {
        outcomes,
        filtered_out,
    })
}

/// A private temporary directory, removed when dropped.
pub struct WorkDir {
    pub path: PathBuf,
}

impl WorkDir {
    pub fn new() -> Result<Self, BuildError> {
        // The counter keeps two folders made at the same instant apart: the clock of some systems (macOS) counts
        // microseconds, and tests make folders from several threads at once.
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = format!(
            "harpia-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = env::temp_dir().join(unique);
        fs::create_dir(&path).map_err(|err| {
            BuildError::CCompiler(format!("cannot create {}: {err}", path.display()))
        })?;
        Ok(Self { path })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
