use std::env;
use std::fs;
use std::process::ExitCode;

use whope::inspect::{self, Stage};
use whope::span::SourceFile;

const USAGE: &str = "\
whope - the whope language compiler

usage:
    whope inspect <file.wh> --tokens    print the tokens of a file
    whope inspect <file.wh> --ast       print the syntax tree of a file
    whope --version                     print the version

Other stages (--hir, --ir, --emit-c, --asm) arrive with later roadmap phases.
";

const STAGES: &[&str] = &["--tokens", "--ast", "--hir", "--ir", "--emit-c", "--asm"];

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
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
        eprintln!("error: missing file\n\nusage: whope inspect <file.wh> --tokens|--ast");
        return ExitCode::from(2);
    };
    let flag = stage.unwrap_or("--tokens");
    let Some(stage) = Stage::from_flag(flag) else {
        eprintln!(
            "error: `{flag}` is not available yet; this version has --tokens and --ast (roadmap phase 1)"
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
    for diagnostic in &result.diagnostics {
        eprint!("\n{}", diagnostic.render(&file));
    }
    let count = result.diagnostics.len();
    eprintln!("\n{count} error{}", if count == 1 { "" } else { "s" });
    ExitCode::FAILURE
}
