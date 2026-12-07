use std::env;
use std::fs;
use std::process::ExitCode;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use harpia::diagnostic::Diagnostic;
use harpia::driver::{self, BuildError, WorkDir};
use harpia::formatter::{self, FormatError};
use harpia::inspect::{self, Stage};
use harpia::modules;
use harpia::project::{self, Project, ProjectError};
use harpia::span::SourceFile;

const USAGE: &str = "\
harpia - the harpia language compiler

usage:
    harpia new <name>                      create a project in a new folder
    harpia init [--name <name>]            make the current folder a project
    harpia run [file.hp] [args...]         compile and run a program (`harpia run -- args` runs the project)
    harpia build [file.hp] [-o <output>]   compile a program to an executable
    harpia build --lib [--shared] [file.hp] [-o <library>] [--header <file.h>]
                                          build the functions the program exports to C (`extern 'c' fn` with a
                                          body) as a static (or shared) library, and their C header
    harpia check [file.hp]                 report errors without compiling
    harpia test [file.hp] [filter]         run the `@test` functions (those whose name contains filter);
        --timeout <seconds>  stop a test that runs longer (default 60, 0 = no limit)
    harpia fmt [--check] [file.hp | folder]...  format files in place (--check: list the unformatted ones, change nothing)
    harpia inspect <file.hp> <stage>       print one compiler stage:
        --tokens    the tokens
        --ast       the syntax tree
        --hir       the checked program, with types
        --emit-c    the generated C
        --recursion which functions recurse, and what is left to do after each call
    harpia lsp                             run the language server (for editors, on stdin and stdout)
    harpia --version                       print the version

Without a file, run, build, check, test and fmt work on the project: the folder with a `harpia.toml`, here or above.
The C compiler is $HARPIA_CC, else $CC, else cc, clang or gcc; $HARPIA_CFLAGS adds flags to it.
";

const STAGES: &[&str] = &[
    "--tokens",
    "--ast",
    "--hir",
    "--emit-c",
    "--recursion",
    "--ir",
    "--asm",
];

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => run_command(&args[1..]),
        Some("build") => build_command(&args[1..]),
        Some("check") => check_command(&args[1..]),
        Some("test") => test_command(&args[1..]),
        Some("fmt") => fmt_command(&args[1..]),
        Some("new") => new_command(&args[1..]),
        Some("init") => init_command(&args[1..]),
        Some("inspect") => inspect_command(&args[1..]),
        Some("lsp") => match args.len() {
            1 => ExitCode::from(harpia::lsp::run() as u8),
            _ => {
                eprintln!("usage: harpia lsp");
                ExitCode::from(2)
            }
        },
        Some("--version" | "-V") => {
            println!("harpia {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("help" | "--help" | "-h") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        None => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
        Some(other) => {
            eprintln!("error: unknown command `{other}`\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn read_source(path: &str) -> Option<SourceFile> {
    match fs::read_to_string(path) {
        Ok(text) => Some(SourceFile::new(path, text)),
        Err(err) => {
            eprintln!("error: cannot read `{path}`: {err}");
            None
        }
    }
}

/// Reads a file to compile, and the files it imports. Errors in finding them are printed, and there is no file.
fn load_source(path: &str) -> Option<SourceFile> {
    match modules::load(path) {
        Ok(loaded) if loaded.diagnostics.is_empty() => Some(loaded.file),
        Ok(loaded) => {
            let _ = report(&loaded.file, &loaded.diagnostics);
            None
        }
        Err(err) => {
            eprintln!("error: cannot read `{path}`: {err}");
            None
        }
    }
}

fn report(file: &SourceFile, diagnostics: &[Diagnostic]) -> ExitCode {
    for (i, diagnostic) in diagnostics.iter().enumerate() {
        if i > 0 {
            eprintln!();
        }
        eprint!("{}", diagnostic.render(file));
    }
    let count = diagnostics.len();
    eprintln!("\n{count} error{}", if count == 1 { "" } else { "s" });
    ExitCode::FAILURE
}

fn report_build_error(file: &SourceFile, error: BuildError) -> ExitCode {
    match error {
        BuildError::Program(diagnostics) => report(file, &diagnostics),
        BuildError::CCompiler(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// A path as the user would type it: relative to the current directory when it is inside it.
fn display_path(path: &Path) -> String {
    let relative = env::current_dir()
        .and_then(|dir| dir.canonicalize())
        .ok()
        .and_then(|dir| path.strip_prefix(dir).ok().map(Path::to_path_buf));
    relative.as_deref().unwrap_or(path).display().to_string()
}

/// The project that contains the current directory. On failure the error is already printed.
fn current_project() -> Option<Project> {
    let found = env::current_dir()
        .map_err(|err| {
            ProjectError::Unreadable(format!("cannot find the current directory: {err}"))
        })
        .and_then(|dir| Project::find(&dir));
    match found {
        Ok(project) => Some(project),
        Err(ProjectError::NotFound(dir)) => {
            eprintln!(
                "error: there is no `{}` in `{}` or in any folder above it\n\n\
                 help: name a file (`harpia run file.hp`), or create a project with `harpia new <name>` or `harpia init`",
                project::MANIFEST,
                dir.display()
            );
            None
        }
        Err(ProjectError::Unreadable(message)) => {
            eprintln!("error: {message}");
            None
        }
        Err(ProjectError::Invalid(file, diagnostics)) => {
            let _ = report(&file, &diagnostics);
            None
        }
    }
}

/// The entry file of a project. On failure the error is already printed.
fn project_entry(project: &Project) -> Option<SourceFile> {
    let entry = project.entry();
    if !entry.is_file() {
        eprintln!(
            "error: the project `{}` has no `{}`\n\nhelp: create it next to `{}`",
            project.manifest.name,
            project::ENTRY,
            project::MANIFEST
        );
        return None;
    }
    load_source(&display_path(&entry))
}

fn new_command(args: &[String]) -> ExitCode {
    let [name] = args else {
        eprintln!("usage: harpia new <name>");
        return ExitCode::from(2);
    };
    if !project::valid_name(name) {
        eprintln!(
            "error: `{name}` is not a valid package name\n\n\
             help: start with a lowercase letter, then use lowercase letters, digits, `_` and `-`"
        );
        return ExitCode::from(2);
    }
    match project::create(Path::new(name), name) {
        Ok(()) => {
            println!("created the project `{name}`\n\nnext:\n    cd {name}\n    harpia run");
            ExitCode::SUCCESS
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            eprintln!(
                "error: `{name}` already exists\n\nhelp: use `harpia init` inside an existing folder"
            );
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("error: cannot create `{name}`: {err}");
            ExitCode::FAILURE
        }
    }
}

fn init_command(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: harpia init [--name <name>]";
    let name = match args {
        [] => None,
        [flag, name] if flag == "--name" => Some(name.clone()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let dir = match env::current_dir().and_then(|dir| dir.canonicalize()) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("error: cannot find the current directory: {err}");
            return ExitCode::FAILURE;
        }
    };
    let name = name.unwrap_or_else(|| {
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    if !project::valid_name(&name) {
        eprintln!(
            "error: `{name}` is not a valid package name\n\n\
             help: choose one with `harpia init --name <name>`: a lowercase letter, then lowercase letters, digits, `_` and `-`"
        );
        return ExitCode::from(2);
    }
    match project::initialize(&dir, &name) {
        Ok(()) => {
            println!("created the project `{name}` here");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn check_command(args: &[String]) -> ExitCode {
    let file = match args {
        [] => {
            let Some(project) = current_project() else {
                return ExitCode::FAILURE;
            };
            project_entry(&project)
        }
        [path] => load_source(path),
        _ => {
            eprintln!("usage: harpia check [file.hp]");
            return ExitCode::from(2);
        }
    };
    let Some(file) = file else {
        return ExitCode::FAILURE;
    };
    match driver::check_for(&file, harpia::sema::Purpose::Check) {
        Ok(_) => ExitCode::SUCCESS,
        Err(diagnostics) => report(&file, &diagnostics),
    }
}

/// `harpia build --lib`: the exported functions of a file or project as a library and a C header.
fn build_library_command(
    path: Option<String>,
    output: Option<PathBuf>,
    header: Option<PathBuf>,
    shared: bool,
) -> ExitCode {
    let kind = if shared {
        driver::LibKind::Shared
    } else {
        driver::LibKind::Static
    };
    let (file, name, folder) = match path {
        Some(path) => {
            let stem = Path::new(&path)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            (load_source(&path), stem, PathBuf::from("."))
        }
        None => {
            let Some(project) = current_project() else {
                return ExitCode::FAILURE;
            };
            let folder = project.root.join(project::OUTPUT_DIR);
            if let Err(err) = fs::create_dir_all(&folder) {
                eprintln!(
                    "error: cannot create the `{}` folder: {err}",
                    project::OUTPUT_DIR
                );
                return ExitCode::FAILURE;
            }
            (
                project_entry(&project),
                project.manifest.name.clone(),
                folder,
            )
        }
    };
    let Some(file) = file else {
        return ExitCode::FAILURE;
    };
    let library = output.unwrap_or_else(|| folder.join(kind.file_name(&name)));
    let header = header.unwrap_or_else(|| library.with_file_name(format!("{name}.h")));
    match driver::build_library(&file, kind, &library, &header) {
        Ok(()) => {
            println!("{}", display_path(&library));
            println!("{}", display_path(&header));
            ExitCode::SUCCESS
        }
        Err(error) => report_build_error(&file, error),
    }
}

fn build_command(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: harpia build [file.hp] [-o <output>]\n       harpia build --lib [--shared] [file.hp] [-o <library>] [--header <file.h>]";
    let mut path = None;
    let mut output = None;
    let mut library = false;
    let mut shared = false;
    let mut header = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--lib" => library = true,
            "--shared" => shared = true,
            "--header" => match rest.next() {
                Some(out) => header = Some(PathBuf::from(out)),
                None => {
                    eprintln!("error: `--header` needs a file name");
                    return ExitCode::from(2);
                }
            },
            "-o" => match rest.next() {
                Some(out) => output = Some(PathBuf::from(out)),
                None => {
                    eprintln!("error: `-o` needs a file name");
                    return ExitCode::from(2);
                }
            },
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown option `{flag}`\n\n{USAGE}");
                return ExitCode::from(2);
            }
            file if path.is_none() => path = Some(file.to_string()),
            _ => {
                eprintln!("error: build takes one file");
                return ExitCode::from(2);
            }
        }
    }
    if (shared || header.is_some()) && !library {
        eprintln!("error: `--shared` and `--header` go with `--lib`\n\n{USAGE}");
        return ExitCode::from(2);
    }
    if library {
        return build_library_command(path, output, header, shared);
    }
    let (file, default_output) = match path {
        // `hello.hp` builds `hello` (or `hello.exe` on Windows) next to the current directory.
        Some(path) => {
            let stem = Path::new(&path).file_stem().unwrap_or_default();
            let output = PathBuf::from(stem).with_extension(env::consts::EXE_EXTENSION);
            (load_source(&path), output)
        }
        // In a project, `target/<name>`.
        None => {
            let Some(project) = current_project() else {
                return ExitCode::FAILURE;
            };
            if let Err(err) = fs::create_dir_all(project.root.join(project::OUTPUT_DIR)) {
                eprintln!(
                    "error: cannot create the `{}` folder: {err}",
                    project::OUTPUT_DIR
                );
                return ExitCode::FAILURE;
            }
            (project_entry(&project), project.output())
        }
    };
    let Some(file) = file else {
        return ExitCode::FAILURE;
    };
    let output = output.unwrap_or(default_output);
    match driver::build(&file, &output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report_build_error(&file, error),
    }
}

fn test_command(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: harpia test [file.hp] [filter] [--timeout <seconds>]";
    let mut timeout = Some(driver::DEFAULT_TEST_TIMEOUT);
    let mut positional = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--timeout" => {
                // `0` means no limit.
                let seconds = rest.next().and_then(|v| v.parse::<f64>().ok());
                match seconds {
                    Some(0.0) => timeout = None,
                    Some(s) if s.is_finite() && s > 0.0 => {
                        timeout = Some(Duration::from_secs_f64(s))
                    }
                    _ => {
                        eprintln!(
                            "error: `--timeout` needs a number of seconds (0 for no limit)\n\n{USAGE}"
                        );
                        return ExitCode::from(2);
                    }
                }
            }
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown option `{flag}`\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other => positional.push(other),
        }
    }
    // A name ending in `.hp` is a file; anything else is the filter, and the tests are those of the project.
    let (path, filter) = match positional.as_slice() {
        [] => (None, None),
        [one] if one.ends_with(".hp") => (Some(*one), None),
        [one] => (None, Some(*one)),
        [path, filter] => (Some(*path), Some(*filter)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let file = match path {
        Some(path) => load_source(path),
        None => {
            let Some(project) = current_project() else {
                return ExitCode::FAILURE;
            };
            project_entry(&project)
        }
    };
    let Some(file) = file else {
        return ExitCode::FAILURE;
    };
    match driver::run_tests(&file, filter, None, timeout) {
        Ok(run) => {
            print!("{}", run.report());
            if run.passed() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => report_build_error(&file, error),
    }
}

fn fmt_command(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: harpia fmt [--check] [file.hp | folder]...";
    let mut check = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--check" => check = true,
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown option `{flag}`\n\n{USAGE}");
                return ExitCode::from(2);
            }
            path => paths.push(path),
        }
    }
    // Folders mean every `.hp` file in them; with nothing named, every `.hp` file of the project.
    let mut files: Vec<String> = Vec::new();
    if paths.is_empty() {
        let Some(project) = current_project() else {
            return ExitCode::FAILURE;
        };
        files.extend(project.sources().iter().map(|p| display_path(p)));
    }
    for path in paths {
        if Path::new(path).is_dir() {
            files.extend(
                project::hp_files_in(Path::new(path))
                    .iter()
                    .map(|p| p.display().to_string()),
            );
        } else {
            files.push(path.to_string());
        }
    }
    let paths = files;

    let mut failed = false;
    let mut unformatted = 0;
    for path in paths {
        let Some(file) = read_source(&path) else {
            failed = true;
            continue;
        };
        let formatted = match formatter::format(&file.text) {
            Ok(text) => text,
            Err(FormatError::Invalid(diagnostics)) => {
                let _ = report(&file, &diagnostics);
                failed = true;
                continue;
            }
            Err(FormatError::Internal(message)) => {
                eprintln!(
                    "error: cannot format `{path}`: {message}\nthis is a bug in `harpia fmt`; the file was left as it is"
                );
                failed = true;
                continue;
            }
        };
        if formatted == file.text {
            continue;
        }
        unformatted += 1;
        if check {
            println!("{path}: not formatted");
        } else if let Err(err) = fs::write(&path, formatted) {
            eprintln!("error: cannot write `{path}`: {err}");
            failed = true;
        } else {
            println!("formatted {path}");
        }
    }
    if failed || (check && unformatted > 0) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run_command(args: &[String]) -> ExitCode {
    // `harpia run` runs the project; `harpia run -- a b` gives it arguments; `harpia run file.hp a b` runs a file.
    let (file, program_args) = match args.split_first() {
        None => (None, &[][..]),
        Some((first, rest)) if first == "--" => (None, rest),
        Some((path, rest)) => (Some(path), rest),
    };
    let file = match file {
        Some(path) => load_source(path),
        None => {
            let Some(project) = current_project() else {
                return ExitCode::FAILURE;
            };
            project_entry(&project)
        }
    };
    let Some(file) = file else {
        return ExitCode::FAILURE;
    };
    let work = match WorkDir::new() {
        Ok(work) => work,
        Err(error) => return report_build_error(&file, error),
    };
    let exe = work
        .path
        .join("program")
        .with_extension(env::consts::EXE_EXTENSION);
    if let Err(error) = driver::build(&file, &exe) {
        return report_build_error(&file, error);
    }
    match Command::new(&exe).args(program_args).status() {
        Ok(status) => match status.code() {
            Some(code) => ExitCode::from(code.clamp(0, 255) as u8),
            // Killed by a signal.
            None => ExitCode::from(134),
        },
        Err(err) => {
            eprintln!("error: cannot start the program: {err}");
            ExitCode::FAILURE
        }
    }
}

fn inspect_command(args: &[String]) -> ExitCode {
    let mut path = None;
    let mut stage = None;
    for arg in args {
        let arg = arg.as_str();
        if STAGES.contains(&arg) {
            if stage.replace(arg).is_some() {
                eprintln!("error: choose one stage to inspect");
                return ExitCode::from(2);
            }
        } else if arg.starts_with('-') {
            eprintln!("error: unknown option `{arg}`\n\n{USAGE}");
            return ExitCode::from(2);
        } else if path.replace(arg).is_some() {
            eprintln!("error: inspect takes one file");
            return ExitCode::from(2);
        }
    }

    let Some(path) = path else {
        eprintln!(
            "error: missing file\n\nusage: harpia inspect <file.hp> --tokens|--ast|--hir|--emit-c|--recursion"
        );
        return ExitCode::from(2);
    };
    let flag = stage.unwrap_or("--tokens");
    let Some(stage) = Stage::from_flag(flag) else {
        eprintln!(
            "error: `{flag}` is not available yet; this version has --tokens, --ast, --hir, --emit-c and --recursion"
        );
        return ExitCode::from(2);
    };

    // The tokens and the syntax tree are those of the file itself; the rest need the files it imports.
    let file = if matches!(stage, Stage::Tokens | Stage::Ast) {
        read_source(path)
    } else {
        load_source(path)
    };
    let Some(file) = file else {
        return ExitCode::FAILURE;
    };
    let result = inspect::inspect(&file, stage);
    print!("{}", result.output);
    if result.diagnostics.is_empty() {
        return ExitCode::SUCCESS;
    }
    report(&file, &result.diagnostics)
}
