//! The compile pipeline and the C compiler call behind `whope build` and `whope run`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cgen;
use crate::diagnostic::Diagnostic;
use crate::hir;
use crate::parser;
use crate::sema;
use crate::span::SourceFile;

/// Parses and checks a file. Stops after parsing when the syntax has errors,
/// so type errors are not reported about code the parser had to guess.
pub fn check(file: &SourceFile) -> Result<hir::Program, Vec<Diagnostic>> {
    let parsed = parser::parse(&file.text);
    if !parsed.diagnostics.is_empty() {
        return Err(parsed.diagnostics);
    }
    let checked = sema::check(&parsed.program);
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
    /// Errors in the whope program.
    Program(Vec<Diagnostic>),
    /// No C compiler could be started, or it rejected the generated C.
    CCompiler(String),
}

/// The C compiler: `$WHOPE_CC`, else `$CC`, else the first of cc, clang, gcc found.
pub fn c_compiler() -> Option<String> {
    for var in ["WHOPE_CC", "CC"] {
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
    let cc = c_compiler().ok_or_else(|| {
        BuildError::CCompiler(
            "no C compiler found; install clang or gcc, or point WHOPE_CC at one".into(),
        )
    })?;

    let work = WorkDir::new()?;
    let c_path = work.path.join("main.c");
    fs::write(&c_path, c_source).map_err(|err| {
        BuildError::CCompiler(format!("cannot write {}: {err}", c_path.display()))
    })?;

    let mut command = Command::new(&cc);
    command
        .args(["-std=c11", "-O2", "-w", "-o"])
        .arg(output)
        .arg(&c_path);
    // Extra flags for the C compiler, such as sanitizers: `WHOPE_CFLAGS="-fsanitize=address"`.
    if let Ok(flags) = env::var("WHOPE_CFLAGS") {
        command.args(flags.split_whitespace());
    }
    // The maths library is separate on Unix; on Windows it is part of the C runtime.
    if !cfg!(windows) {
        command.arg("-lm");
    }
    let result = command
        .output()
        .map_err(|err| BuildError::CCompiler(format!("cannot run `{cc}`: {err}")))?;
    if !result.status.success() {
        return Err(BuildError::CCompiler(format!(
            "the C compiler `{cc}` rejected the generated code; this is a bug in whope.\n{}",
            String::from_utf8_lossy(&result.stderr).trim_end()
        )));
    }
    Ok(())
}

/// A private temporary directory, removed when dropped.
pub struct WorkDir {
    pub path: PathBuf,
}

impl WorkDir {
    pub fn new() -> Result<Self, BuildError> {
        let unique = format!(
            "whope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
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
