use std::env;
use std::fs;
use std::process::ExitCode;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use whope::diagnostic::Diagnostic;
use whope::driver::{self, BuildError, WorkDir};
use whope::formatter::{self, FormatError};
use whope::inspect::{self, Stage};
use whope::span::SourceFile;

const USAGE: &str = "\
whope - the whope language compiler

usage:
    whope run <file.wh> [args...]         compile and run a program
    whope build <file.wh> [-o <output>]   compile a program to an executable
    whope check <file.wh>                 report errors without compiling
    whope test <file.wh> [filter]         run the `@test` functions (those whose name contains filter);
        --timeout <seconds>  stop a test that runs longer (default 60, 0 = no limit)
    whope fmt [--check] <file.wh>...      format files in place (--check: list the unformatted ones, change nothing)
    whope inspect <file.wh> <stage>       print one compiler stage:
        --tokens    the tokens
        --ast       the syntax tree
        --hir       the checked program, with types
        --emit-c    the generated C
        --recursion which functions recurse, and what is left to do after each call
    whope --version                       print the version

The C compiler is $WHOPE_CC, else $CC, else cc, clang or gcc; $WHOPE_CFLAGS adds flags to it.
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
        Some("inspect") => inspect_command(&args[1..]),
        Some("--version" | "-V") => {
            println!("whope {}", env!("CARGO_PKG_VERSION"));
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

fn check_command(args: &[String]) -> ExitCode {
    let [path] = args else {
        eprintln!("usage: whope check <file.wh>");
        return ExitCode::from(2);
    };
    let Some(file) = read_source(path) else {
        return ExitCode::FAILURE;
    };
    match driver::check(&file) {
        Ok(_) => ExitCode::SUCCESS,
        Err(diagnostics) => report(&file, &diagnostics),
    }
}

fn build_command(args: &[String]) -> ExitCode {
    let mut path = None;
    let mut output = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-o" => match rest.next() {
                Some(out) => output = Some(PathBuf::from(out)),
                None => {
                    eprintln!("error: `-o` needs a file name");
                    return ExitCode::from(2);
                }
            },
            flag if flag.starts_with('-') => {
                eprintln!(
                    "error: unknown option `{flag}`\n\nusage: whope build <file.wh> [-o <output>]"
                );
                return ExitCode::from(2);
            }
            file if path.is_none() => path = Some(file.to_string()),
            _ => {
                eprintln!("error: build takes one file");
                return ExitCode::from(2);
            }
        }
    }
    let Some(path) = path else {
        eprintln!("usage: whope build <file.wh> [-o <output>]");
        return ExitCode::from(2);
    };
    // `hello.wh` builds `hello` (or `hello.exe` on Windows) next to the current directory.
    let output = output.unwrap_or_else(|| {
        let stem = Path::new(&path).file_stem().unwrap_or_default();
        PathBuf::from(stem).with_extension(env::consts::EXE_EXTENSION)
    });
    let Some(file) = read_source(&path) else {
        return ExitCode::FAILURE;
    };
    match driver::build(&file, &output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report_build_error(&file, error),
    }
}

fn test_command(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: whope test <file.wh> [filter] [--timeout <seconds>]";
    let mut timeout = Some(driver::DEFAULT_TEST_TIMEOUT);
    let mut positional = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--timeout" => {
                // `0` means no limit.
                let seconds = rest.next().and_then(|v| v.parse::<f64>().ok());
                match seconds {
                    Some(s) if s == 0.0 => timeout = None,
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
    let (path, filter) = match positional.as_slice() {
        [path] => (*path, None),
        [path, filter] => (*path, Some(*filter)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let Some(file) = read_source(path) else {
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
    const USAGE: &str = "usage: whope fmt [--check] <file.wh>...";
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
    if paths.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    let mut failed = false;
    let mut unformatted = 0;
    for path in paths {
        let Some(file) = read_source(path) else {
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
                    "error: cannot format `{path}`: {message}\nthis is a bug in `whope fmt`; the file was left as it is"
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
        } else if let Err(err) = fs::write(path, formatted) {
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
    let Some((path, program_args)) = args.split_first() else {
        eprintln!("usage: whope run <file.wh> [args...]");
        return ExitCode::from(2);
    };
    let Some(file) = read_source(path) else {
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
            "error: missing file\n\nusage: whope inspect <file.wh> --tokens|--ast|--hir|--emit-c|--recursion"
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

    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("error: cannot read `{path}`: {err}");
            return ExitCode::FAILURE;
        }
    };
    let file = SourceFile::new(path, text);
    let result = inspect::inspect(&file, stage);
    print!("{}", result.output);
    if result.diagnostics.is_empty() {
        return ExitCode::SUCCESS;
    }
    report(&file, &result.diagnostics)
}
