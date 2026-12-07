//! Projects: the `harpia.toml` manifest, finding the project a command runs in, and creating one.
//!
//! A project is a folder with a `harpia.toml` and a `main.hp`. Commands that take a file also work with no
//! file inside a project, and then use the entry file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml::Spanned;

use crate::diagnostic::Diagnostic;
use crate::span::{SourceFile, Span};

/// The manifest's file name.
pub const MANIFEST: &str = "harpia.toml";
/// The entry file of a project, next to its manifest.
pub const ENTRY: &str = "main.hp";
/// Where `harpia build` puts the executable of a project.
pub const OUTPUT_DIR: &str = "target";

#[derive(Debug, PartialEq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    /// The version of the language the project is written for; checked for its shape only.
    pub harpia: Option<String>,
    /// The C libraries to link (`[link]`).
    pub link: Link,
}

/// What the linker is told about the C libraries of a program: `-L` for each folder, `-l` for each library.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Link {
    pub libs: Vec<String>,
    /// Folders to look for libraries in, as the manifest wrote them.
    pub paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    package: RawPackage,
    dependencies: Option<Spanned<toml::Table>>,
    link: Option<RawLink>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLink {
    #[serde(default)]
    libs: Vec<Spanned<String>>,
    #[serde(default)]
    paths: Vec<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackage {
    name: Spanned<String>,
    version: Spanned<String>,
    harpia: Option<Spanned<String>>,
}

fn span_of<T>(value: &Spanned<T>) -> Span {
    let range = value.span();
    Span::new(range.start, range.end)
}

/// Reads the text of a `harpia.toml`. The errors point into `text`.
///
/// - E0301: the file is not TOML, has a key or table the manifest does not have, misses `[package]`, `name` or
///   `version`, or has a value of the wrong type.
/// - E0302: a `name`, `version` or `harpia` that is not written the way the manifest asks.
/// - E0299: `[dependencies]` with something in it.
pub fn parse_manifest(text: &str) -> Result<Manifest, Vec<Diagnostic>> {
    let raw: RawManifest = match toml::from_str(text) {
        Ok(raw) => raw,
        Err(err) => {
            let range = err.span().unwrap_or(0..0);
            let mut diagnostic = Diagnostic::error(
                "E0301",
                err.message().to_string(),
                Span::new(range.start, range.end),
            );
            if err.message().contains("missing field") {
                diagnostic = diagnostic.with_help(
                    "a manifest starts with `[package]`, with a `name` and a `version`: \
                     `name = \"hello\"` and `version = \"0.1.0\"`",
                );
            }
            return Err(vec![diagnostic]);
        }
    };

    let mut diagnostics = Vec::new();
    let package = raw.package;
    if !valid_name(package.name.get_ref()) {
        diagnostics.push(
            Diagnostic::error(
                "E0302",
                format!("`{}` is not a valid package name", package.name.get_ref()),
                span_of(&package.name),
            )
            .with_help(
                "start with a lowercase letter, then use lowercase letters, digits, `_` and `-`: `my_app`",
            ),
        );
    }
    if !valid_version(package.version.get_ref()) {
        diagnostics.push(
            Diagnostic::error(
                "E0302",
                format!("`{}` is not a version", package.version.get_ref()),
                span_of(&package.version),
            )
            .with_help("write three numbers: `0.1.0`"),
        );
    }
    if let Some(harpia) = &package.harpia
        && !valid_language_version(harpia.get_ref())
    {
        diagnostics.push(
            Diagnostic::error(
                "E0302",
                format!("`{}` is not a language version", harpia.get_ref()),
                span_of(harpia),
            )
            .with_help("write the major and minor numbers: `harpia = \"0.1\"`"),
        );
    }
    if let Some(dependencies) = &raw.dependencies
        && !dependencies.get_ref().is_empty()
    {
        diagnostics.push(
            Diagnostic::error(
                "E0299",
                "dependencies on other packages are not scheduled yet",
                span_of(dependencies),
            )
            .with_help(
                "leave `[dependencies]` empty; the roadmap lists packages under \"Not scheduled\"",
            ),
        );
    }
    let mut link = Link::default();
    if let Some(raw_link) = &raw.link {
        for lib in &raw_link.libs {
            if !valid_library(lib.get_ref()) {
                diagnostics.push(
                    Diagnostic::error(
                        "E0302",
                        format!("`{}` is not a library name", lib.get_ref()),
                        span_of(lib),
                    )
                    .with_help(
                        "write the name the linker takes after `-l`: `libs = [\"m\", \"sqlite3\"]`",
                    ),
                );
            }
            link.libs.push(lib.get_ref().clone());
        }
        for path in &raw_link.paths {
            if path.get_ref().is_empty() {
                diagnostics.push(Diagnostic::error(
                    "E0302",
                    "a folder in `paths` cannot be empty",
                    span_of(path),
                ));
            }
            link.paths.push(path.get_ref().clone());
        }
    }
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    Ok(Manifest {
        link,
        name: package.name.into_inner(),
        version: package.version.into_inner(),
        harpia: package.harpia.map(Spanned::into_inner),
    })
}

/// A package name: a lowercase letter, then lowercase letters, digits, `_` and `-`.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// What follows `-l`: letters, digits and `_ - . +`, not starting with `-`.
fn valid_library(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
}

/// `MAJOR.MINOR.PATCH`, three numbers.
fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| is_number(p))
}

/// `MAJOR.MINOR`, or `MAJOR.MINOR.PATCH`.
fn valid_language_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (parts.len() == 2 || parts.len() == 3) && parts.iter().all(|p| is_number(p))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// A project found on disk.
#[derive(Debug)]
pub struct Project {
    pub root: PathBuf,
    pub manifest: Manifest,
}

pub enum ProjectError {
    /// No `harpia.toml` in the folder or in any folder above it.
    NotFound(PathBuf),
    Unreadable(String),
    /// The manifest has errors, which point into this file.
    Invalid(SourceFile, Vec<Diagnostic>),
}

impl Project {
    /// The project that contains `start`: the nearest folder, going up, with a `harpia.toml`.
    pub fn find(start: &Path) -> Result<Project, ProjectError> {
        let start = start.canonicalize().map_err(|err| {
            ProjectError::Unreadable(format!("cannot read `{}`: {err}", start.display()))
        })?;
        let root = start
            .ancestors()
            .find(|dir| dir.join(MANIFEST).is_file())
            .ok_or_else(|| ProjectError::NotFound(start.clone()))?
            .to_path_buf();
        let path = root.join(MANIFEST);
        let text = fs::read_to_string(&path).map_err(|err| {
            ProjectError::Unreadable(format!("cannot read `{}`: {err}", path.display()))
        })?;
        match parse_manifest(&text) {
            Ok(manifest) => Ok(Project { root, manifest }),
            Err(diagnostics) => Err(ProjectError::Invalid(
                SourceFile::new(path.display().to_string(), text),
                diagnostics,
            )),
        }
    }

    /// The libraries to link, with the folders made absolute from the project's root.
    pub fn link(&self) -> Link {
        Link {
            libs: self.manifest.link.libs.clone(),
            paths: self
                .manifest
                .link
                .paths
                .iter()
                .map(|p| self.root.join(p).display().to_string())
                .collect(),
        }
    }

    pub fn entry(&self) -> PathBuf {
        self.root.join(ENTRY)
    }

    /// Where `harpia build` puts the executable.
    pub fn output(&self) -> PathBuf {
        self.root
            .join(OUTPUT_DIR)
            .join(&self.manifest.name)
            .with_extension(std::env::consts::EXE_EXTENSION)
    }

    /// Every `.hp` file of the project, sorted. The output folder and hidden folders are left out.
    pub fn sources(&self) -> Vec<PathBuf> {
        hp_files_in(&self.root)
    }
}

/// Every `.hp` file in `dir` and below it, sorted, without `target` and folders that start with `.`.
pub fn hp_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(dir, &mut files);
    files.sort();
    files
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if name != OUTPUT_DIR && !name.starts_with('.') {
                collect(&path, files);
            }
        } else if path.extension().is_some_and(|ext| ext == "hp") {
            files.push(path);
        }
    }
}

/// The text of a new manifest.
pub fn manifest_text(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n")
}

fn entry_text(name: &str) -> String {
    format!("fn main() {{\n    print(\"Hello from {name}!\")\n}}\n")
}

const GITIGNORE: &str = "/target\n";

/// Creates a project in `dir`, which must not exist (`harpia new`).
pub fn create(dir: &Path, name: &str) -> io::Result<()> {
    fs::create_dir(dir)?;
    initialize(dir, name)
}

/// Adds the manifest to `dir`, and an entry file when there is none (`harpia init`). It never overwrites a file
/// and refuses a folder that already has a manifest.
pub fn initialize(dir: &Path, name: &str) -> io::Result<()> {
    let manifest = dir.join(MANIFEST);
    if manifest.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("`{}` already has a {MANIFEST}", dir.display()),
        ));
    }
    fs::write(&manifest, manifest_text(name))?;
    for (file, text) in [
        (ENTRY, entry_text(name)),
        (".gitignore", GITIGNORE.to_string()),
    ] {
        let path = dir.join(file);
        if !path.exists() {
            fs::write(path, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(text: &str) -> Vec<&'static str> {
        parse_manifest(text)
            .err()
            .unwrap()
            .iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn a_manifest_is_read() {
        let manifest = parse_manifest(
            "[package]\nname = \"weather\"\nversion = \"0.2.0\"\nharpia = \"0.2\"\n\n[dependencies]\n",
        )
        .unwrap();
        assert_eq!(manifest.name, "weather");
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.harpia.as_deref(), Some("0.2"));
    }

    #[test]
    fn the_new_manifest_is_valid() {
        assert!(parse_manifest(&manifest_text("my-app_2")).is_ok());
    }

    #[test]
    fn shape_errors_are_e0301() {
        assert_eq!(codes("[package"), ["E0301"]);
        assert_eq!(codes(""), ["E0301"]);
        assert_eq!(codes("[package]\nname = \"a\"\n"), ["E0301"]);
        assert_eq!(
            codes("[package]\nname = 1\nversion = \"0.1.0\"\n"),
            ["E0301"]
        );
        assert_eq!(
            codes("[package]\nname = \"a\"\nversion = \"0.1.0\"\nauthor = \"x\"\n"),
            ["E0301"]
        );
        assert_eq!(
            codes("[package]\nname = \"a\"\nversion = \"0.1.0\"\n[extra]\n"),
            ["E0301"]
        );
    }

    #[test]
    fn value_errors_are_e0302() {
        assert_eq!(
            codes("[package]\nname = \"My App\"\nversion = \"1\"\nharpia = \"x\"\n"),
            ["E0302", "E0302", "E0302"]
        );
    }

    #[test]
    fn dependencies_are_not_scheduled() {
        assert_eq!(
            codes(
                "[package]\nname = \"a\"\nversion = \"0.1.0\"\n[dependencies]\n\"github.com/ana/json\" = \"1\"\n"
            ),
            ["E0299"]
        );
    }

    #[test]
    fn names() {
        assert!(valid_name("a"));
        assert!(valid_name("hello-world_2"));
        assert!(!valid_name(""));
        assert!(!valid_name("Hello"));
        assert!(!valid_name("2fast"));
        assert!(!valid_name("a b"));
    }
}
