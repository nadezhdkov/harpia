//! Programs of several files: loading what a file imports, and linking the files into one program.
//!
//! `import ./api` names a module, written in `api.hp` or in the folder `api/` (whose `.hp` files are one module).
//! It is found next to the file that imports it; `import ../shared/util` goes up a folder. Inside the file, what
//! the module declares `pub` is reached with the module's name: `api.fetch(x)`, `api.LIMIT`, `api.Client` as a type,
//! `api.Shape.Circle(r)` as a value and as a pattern.
//!
//! # How it works
//!
//! [`load`] reads the entry file and, going down the imports, every file they name, and puts the texts one after
//! the other in a [`SourceFile`] (see `span`), so each `Span` is a place in one text and errors can name the file.
//! It reports the errors of finding files: a module that does not exist, an import cycle, a name that cannot be
//! used.
//!
//! [`link`] then parses each file and rewrites names, so that the rest of the compiler sees one program with no
//! modules: what module `api` declares is renamed `api.name`, in the declaration and in every use, inside `api`
//! and in the files that import it (`api.fetch(x)` becomes a call to the function named `api.fetch`). A name with a
//! dot cannot be written by the programmer, so it never clashes, and the messages of the checker show it the way
//! it is written. The rewrite follows the scopes (a parameter named like a function hides the function) and
//! applies `pub`.
//!
//! Not done yet: `pub` on fields and methods is not checked (only on the items of a module), and a file that no
//! import reaches is not part of the program.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::ast::*;
use crate::diagnostic::Diagnostic;
use crate::parser;
use crate::sema::{STD_LATER, STD_MODULES, closest};
use crate::span::{FilePart, SourceFile, Span};
use crate::token::Keyword;

/// The program of a file and the errors of finding its imports.
pub struct Loaded {
    pub file: SourceFile,
    /// E0259, E0260 and E0261; they point into `file`.
    pub diagnostics: Vec<Diagnostic>,
}

/// Whether an import path names a file or a folder of the project (`./api`, `../shared/util`) rather than the
/// standard library or a package.
pub fn is_local_import(path: &str) -> bool {
    path.starts_with("./") || path.starts_with("../")
}

/// The name an import gives its module: the last part of the path.
fn alias_of(path: &str) -> &str {
    match embedded_module(path) {
        Some((name, _)) => name,
        None => path.trim_end_matches('/').rsplit('/').next().unwrap_or(""),
    }
}

/// Standard library modules written in Harpia. Their text is part of the compiler: `import std.json` loads it as
/// a module named `json`, as `import ./json` would load a file, so what it declares is renamed and checked like
/// the program's own code.
const EMBEDDED: &[(&str, &str)] = &[("json", include_str!("std/json.hp"))];

/// The name and text of the embedded module an import path names (`std.json`), if it is one.
fn embedded_module(path: &str) -> Option<(&'static str, &'static str)> {
    let name = path.strip_prefix("std.")?;
    EMBEDDED.iter().find(|(n, _)| *n == name).copied()
}

/// The names of the standard library modules written in Harpia.
pub(crate) fn embedded_names() -> impl Iterator<Item = &'static str> {
    EMBEDDED.iter().map(|(name, _)| *name)
}

/// Whether an import brings in a module of files: a local one, or a standard one written in Harpia.
fn is_module_import(path: &str) -> bool {
    is_local_import(path) || embedded_module(path).is_some()
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A path as shown to the user: with `/` on every system, so messages and expected outputs are the same.
fn shown(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// Removes `.` and folds `..`, without touching the disk, so the path of an imported file reads the way the user
/// would write it.
fn normalize(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                _ => parts.push(component),
            },
            other => parts.push(other),
        }
    }
    parts.iter().collect()
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// Reads `path` and every file it imports. The only `Err` is not being able to read `path` itself.
pub fn load(path: &str) -> io::Result<Loaded> {
    let text = fs::read_to_string(path)?;
    Ok(load_text(path, text))
}

/// Like [`load`], for a file whose text is already read.
pub fn load_text(path: &str, text: String) -> Loaded {
    load_with(path, text, HashMap::new())
}

/// Like [`load_text`], where some other files are read from `open` (by real path) instead of the disk: the texts
/// an editor has open and has not saved.
pub fn load_with(path: &str, text: String, open: HashMap<PathBuf, String>) -> Loaded {
    let mut loader = Loader {
        open,
        text: String::new(),
        parts: Vec::new(),
        diagnostics: Vec::new(),
        loaded: HashMap::new(),
        embedded: HashMap::new(),
        stack: Vec::new(),
        keys: HashSet::new(),
    };
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    loader.loaded.insert(canonical.clone(), String::new());
    loader.stack.push((canonical, path.to_string()));
    let entry = loader.add_file(path.to_string(), &text, "");
    loader.process(entry);

    let Loader {
        text,
        mut parts,
        diagnostics,
        ..
    } = loader;
    // A program of one file is a plain `SourceFile`.
    if parts.len() == 1 {
        parts.clear();
        return Loaded {
            file: SourceFile::new(path, text.trim_end_matches('\n').to_string()),
            diagnostics,
        };
    }
    Loaded {
        file: SourceFile::merged(path, text, parts),
        diagnostics,
    }
}

struct Loader {
    /// Files read from here, not from the disk.
    open: HashMap<PathBuf, String>,
    text: String,
    parts: Vec<FilePart>,
    diagnostics: Vec<Diagnostic>,
    /// The modules loaded so far, by the real path of their file or folder, with the name each was given.
    loaded: HashMap<PathBuf, String>,
    /// The embedded standard library modules loaded so far, with the name each was given.
    embedded: HashMap<&'static str, String>,
    /// The modules being loaded, to see an import that goes back to one of them: real path and display path.
    stack: Vec<(PathBuf, String)>,
    keys: HashSet<String>,
}

/// What an import path found on disk.
enum Found {
    File(PathBuf),
    Folder(PathBuf, Vec<PathBuf>),
}

impl Loader {
    /// Appends a file's text; returns its index among the parts.
    fn add_file(&mut self, name: String, text: &str, module: &str) -> usize {
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        self.text.push('\n');
        self.parts.push(FilePart {
            name,
            start,
            end,
            module: module.to_string(),
            imports: Vec::new(),
        });
        self.parts.len() - 1
    }

    fn error(&mut self, code: &'static str, message: String, span: Span, help: Option<String>) {
        let mut diagnostic = Diagnostic::error(code, message, span);
        if let Some(help) = help {
            diagnostic = diagnostic.with_help(help);
        }
        self.diagnostics.push(diagnostic);
    }

    /// Follows the imports of the file that is part `index`.
    fn process(&mut self, index: usize) {
        let (start, end, name) = {
            let part = &self.parts[index];
            (part.start, part.end, part.name.clone())
        };
        let parsed = parser::parse_range(&self.text, start, end);
        let dir = Path::new(&name)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut imports: Vec<(String, String)> = Vec::new();

        for item in &parsed.program.items {
            let ItemKind::Import(import) = &item.kind else {
                continue;
            };
            if !is_module_import(&import.path) {
                continue;
            }
            let alias = alias_of(&import.path).to_string();
            if !is_identifier(&alias) || Keyword::from_word(&alias).is_some() {
                self.error(
                    "E0261",
                    format!("`{alias}` cannot be the name of a module"),
                    import.span,
                    Some(
                        "a module is named after its file or folder, so that must be a name: \
                         letters, digits and `_`, not starting with a digit"
                            .to_string(),
                    ),
                );
                continue;
            }
            if imports.iter().any(|(a, _)| *a == alias) {
                self.error(
                    "E0261",
                    format!("two imports are named `{alias}`"),
                    import.span,
                    Some("rename one of the files or folders".to_string()),
                );
                continue;
            }
            if let Some((name, source)) = embedded_module(&import.path) {
                let key = match self.embedded.get(name) {
                    Some(key) => key.clone(),
                    None => {
                        let key = self.fresh_key(name);
                        self.embedded.insert(name, key.clone());
                        let index = self.add_file(format!("std/{name}.hp"), source, &key);
                        self.process(index);
                        key
                    }
                };
                imports.push((alias, key));
                continue;
            }
            let found = match self.find(&dir, &import.path, import.span) {
                Some(found) => found,
                None => continue,
            };
            let real = match &found {
                Found::File(path) | Found::Folder(path, _) => {
                    fs::canonicalize(path).unwrap_or_else(|_| path.clone())
                }
            };

            if let Some(key) = self.loaded.get(&real).cloned() {
                if let Some(at) = self.stack.iter().position(|(p, _)| *p == real) {
                    let chain: Vec<String> = self.stack[at..]
                        .iter()
                        .map(|(_, shown)| shown.clone())
                        .chain(std::iter::once(self.stack[at].1.clone()))
                        .collect();
                    self.error(
                        "E0260",
                        format!("import cycle: {}", chain.join(" -> ")),
                        import.span,
                        Some("move what both need into a third module".to_string()),
                    );
                    continue;
                }
                imports.push((alias, key));
                continue;
            }

            let key = self.fresh_key(&alias);
            self.loaded.insert(real.clone(), key.clone());
            let shown = match &found {
                Found::File(path) | Found::Folder(path, _) => shown(path),
            };
            self.stack.push((real, shown));
            match found {
                Found::File(path) => self.load_file(&path, &key, import.span),
                Found::Folder(_, files) => {
                    for path in files {
                        self.load_file(&path, &key, import.span);
                    }
                }
            }
            self.stack.pop();
            imports.push((alias, key));
        }
        self.parts[index].imports = imports;
    }

    fn load_file(&mut self, path: &Path, key: &str, at: Span) {
        let read = match self
            .open
            .get(&fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
        {
            Some(text) => Ok(text.clone()),
            None => fs::read_to_string(path),
        };
        match read {
            Ok(text) => {
                let index = self.add_file(shown(path), &text, key);
                self.process(index);
            }
            Err(err) => self.error(
                "E0259",
                format!("cannot read `{}`: {err}", shown(path)),
                at,
                None,
            ),
        }
    }

    /// A name for a module that no other module has: `api`, then `api_2`, `api_3`.
    fn fresh_key(&mut self, alias: &str) -> String {
        let mut key = alias.to_string();
        let mut n = 2;
        while self.keys.contains(&key) {
            key = format!("{alias}_{n}");
            n += 1;
        }
        self.keys.insert(key.clone());
        key
    }

    /// The file `<path>.hp` or the folder `<path>` that `import <path>` names, next to `dir`.
    fn find(&mut self, dir: &Path, import: &str, span: Span) -> Option<Found> {
        let relative = import.trim_end_matches('/');
        let base = normalize(&dir.join(relative));
        let file = PathBuf::from(format!("{}.hp", base.display()));
        let is_file = file.is_file();
        let is_folder = base.is_dir();
        match (is_file, is_folder) {
            (true, true) => {
                self.error(
                    "E0259",
                    format!("`{import}` is both a file and a folder"),
                    span,
                    Some(format!(
                        "`{}` and `{}` both exist; rename one of them",
                        shown(&file),
                        shown(&base)
                    )),
                );
                None
            }
            (true, false) => Some(Found::File(file)),
            (false, true) => {
                let mut files: Vec<PathBuf> = fs::read_dir(&base)
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "hp"))
                            .collect()
                    })
                    .unwrap_or_default();
                files.sort();
                if files.is_empty() {
                    self.error(
                        "E0259",
                        format!("the folder `{}` has no `.hp` files", shown(&base)),
                        span,
                        None,
                    );
                    return None;
                }
                Some(Found::Folder(base, files))
            }
            (false, false) => {
                self.error(
                    "E0259",
                    format!("cannot find the module `{import}`"),
                    span,
                    Some(format!(
                        "looked for the file `{}` and the folder `{}`",
                        shown(&file),
                        shown(&base)
                    )),
                );
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Linking
// ---------------------------------------------------------------------------

/// Parses the files of `file` and rewrites their names into one program (see the module docs). For a program of
/// one file this is `parser::parse`.
pub fn link(file: &SourceFile) -> Result<Program, Vec<Diagnostic>> {
    if file.parts.is_empty() {
        let parsed = parser::parse(&file.text);
        return match parsed.diagnostics.is_empty() {
            true => Ok(parsed.program),
            false => Err(parsed.diagnostics),
        };
    }

    let mut diagnostics = Vec::new();
    let mut programs = Vec::new();
    for part in &file.parts {
        let parsed = parser::parse_range(&file.text, part.start, part.end);
        diagnostics.extend(parsed.diagnostics);
        programs.push(parsed.program);
    }
    if !diagnostics.is_empty() {
        diagnostics.sort_by_key(|d| d.span.start);
        return Err(diagnostics);
    }

    // What each module declares, and which of it is `pub`.
    let mut modules: HashMap<String, HashMap<String, Declared>> = HashMap::new();
    for (part, program) in file.parts.iter().zip(&programs) {
        let declared = modules.entry(part.module.clone()).or_default();
        for item in &program.items {
            if let Some((name, word)) = declared_name(&item.kind) {
                declared.entry(name).or_insert(Declared {
                    is_pub: item.is_pub,
                    word,
                });
            }
        }
    }

    let mut unused_imports = Vec::new();
    let std_names: HashSet<&str> = STD_MODULES
        .iter()
        .chain(STD_LATER)
        .copied()
        .chain(embedded_names())
        .collect();
    let mut items = Vec::new();
    for (part, program) in file.parts.iter().zip(programs) {
        let own = &modules[&part.module];
        let aliases: HashMap<&str, &str> = part
            .imports
            .iter()
            .map(|(alias, key)| (alias.as_str(), key.as_str()))
            .collect();

        // The standard library modules this file imports; they are names in the file, like the aliases.
        let std_imported: HashSet<String> = program
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                ItemKind::Import(import) if embedded_module(&import.path).is_none() => {
                    import.path.strip_prefix("std.")
                }
                _ => None,
            })
            .map(|module| module.split('.').next().unwrap_or(module).to_string())
            .collect();

        let mut kept = Vec::new();
        let mut local_imports: Vec<(String, Span)> = Vec::new();
        for item in program.items {
            match &item.kind {
                ItemKind::Import(import) if is_module_import(&import.path) => {
                    let alias = alias_of(&import.path);
                    let clash = if own.contains_key(alias) {
                        Some("something this module declares")
                    } else if std_imported.contains(alias) {
                        Some("the standard library module this file imports")
                    } else {
                        None
                    };
                    local_imports.push((alias.to_string(), import.span));
                    if let Some(what) = clash {
                        diagnostics.push(
                            Diagnostic::error(
                                "E0261",
                                format!("`{alias}` names an import and also {what}"),
                                import.span,
                            )
                            .with_help("rename the file or the folder"),
                        );
                    }
                }
                _ => kept.push(item),
            }
        }

        let mut renamer = Renamer {
            module: &part.module,
            own,
            aliases: &aliases,
            modules: &modules,
            root: modules.get("").unwrap_or(&EMPTY),
            std_names: &std_names,
            std_imported: &std_imported,
            scopes: Vec::new(),
            type_params: Vec::new(),
            diagnostics: &mut diagnostics,
            used: HashSet::new(),
        };
        for mut item in kept {
            renamer.item(&mut item);
            items.push(item);
        }
        let used = renamer.used;
        for (alias, span) in local_imports {
            if !used.contains(&alias) && aliases.contains_key(alias.as_str()) {
                unused_imports.push(
                    Diagnostic::error("E0334", format!("the import `{alias}` is never used"), span)
                        .with_help(format!("use `{alias}.name`, or remove the import")),
                );
            }
        }
    }

    // With other mistakes, a use of an import may have been missed.
    if diagnostics.is_empty() {
        diagnostics.extend(unused_imports);
    }
    if !diagnostics.is_empty() {
        diagnostics.sort_by_key(|d| d.span.start);
        return Err(diagnostics);
    }
    Ok(Program { items })
}

static EMPTY: std::sync::LazyLock<HashMap<String, Declared>> =
    std::sync::LazyLock::new(HashMap::new);

#[derive(Clone, Copy)]
struct Declared {
    is_pub: bool,
    /// How it is declared, for messages: `fn`, `struct`, ...
    word: &'static str,
}

/// The name an item declares in its module, and the keyword it is declared with. A C function declared with
/// `extern` is a name of its module like any function (`native.abs`); C still knows it by its own name.
fn declared_name(kind: &ItemKind) -> Option<(String, &'static str)> {
    match kind {
        ItemKind::Fn(decl) => Some((decl.name.name.clone(), "fn")),
        ItemKind::Struct(decl) => Some((decl.name.name.clone(), "struct")),
        ItemKind::Class(decl) => Some((decl.name.name.clone(), "class")),
        ItemKind::Enum(decl) => Some((decl.name.name.clone(), "enum")),
        ItemKind::Interface(decl) => Some((decl.name.name.clone(), "interface")),
        ItemKind::Const(decl) => match &decl.pattern.kind {
            PatternKind::Name(name) => Some((name.clone(), "const")),
            _ => None,
        },
        ItemKind::ExternFn { decl, .. } => Some((decl.name.name.clone(), "extern fn")),
        ItemKind::Import(_) => None,
    }
}

/// Rewrites the names of one file.
struct Renamer<'a> {
    /// The module of the file; empty for the entry file, whose own names are not renamed.
    module: &'a str,
    /// What the file's module declares (all its files together).
    own: &'a HashMap<String, Declared>,
    /// The modules the file imports, by the name written in the file.
    aliases: &'a HashMap<&'a str, &'a str>,
    modules: &'a HashMap<String, HashMap<String, Declared>>,
    /// What the entry file declares: a module cannot use it.
    root: &'a HashMap<String, Declared>,
    std_names: &'a HashSet<&'a str>,
    /// The standard library modules the file imports.
    std_imported: &'a HashSet<String>,
    /// Names of variables, one set for each block being walked.
    scopes: Vec<HashSet<String>>,
    /// Names of type parameters, one set for each generic being walked.
    type_params: Vec<HashSet<String>>,
    diagnostics: &'a mut Vec<Diagnostic>,
    /// The imports of the file that something used: `alias.member` appeared.
    used: HashSet<String>,
}

impl Renamer<'_> {
    fn qualified(&self, name: &str) -> String {
        format!("{}.{name}", self.module)
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.contains(name))
    }

    fn is_type_param(&self, name: &str) -> bool {
        self.type_params.iter().any(|s| s.contains(name))
    }

    fn declare(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string());
        }
    }

    /// The name that an item of this file's own module has outside it.
    fn rename_own(&self, name: &mut String) {
        if !self.module.is_empty() && self.own.contains_key(name.as_str()) {
            *name = self.qualified(name);
        }
    }

    /// A name a module uses that only the entry file declares: the entry file imports the module, not the other
    /// way round, so the module cannot see it. Reports it and says whether it was.
    fn outside(&mut self, name: &str, span: Span, code: &'static str, what: &str) -> bool {
        if self.module.is_empty() || self.own.contains_key(name) || !self.root.contains_key(name) {
            return false;
        }
        self.diagnostics.push(
            Diagnostic::error(code, format!("unknown {what} `{name}`"), span).with_help(format!(
                "`{name}` is declared in the entry file, which a module cannot use; \
                 move it into a module and import that"
            )),
        );
        true
    }

    /// `alias.member`: checks the module has it and says it is `pub`, and gives the name it has now.
    fn member(&mut self, alias: &str, member: &Ident, span: Span) -> Option<String> {
        let key = self.aliases[alias];
        self.used.insert(alias.to_string());
        let declared = &self.modules[key];
        match declared.get(&member.name) {
            Some(d) if d.is_pub => Some(format!("{key}.{}", member.name)),
            Some(d) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0263",
                        format!("`{}` is private to `{alias}`", member.name),
                        span,
                    )
                    .with_help(format!(
                        "declare it `pub {} {}` in the module to use it from here",
                        d.word, member.name
                    )),
                );
                None
            }
            None => {
                let mut diagnostic =
                    Diagnostic::error("E0262", format!("`{alias}` has no `{}`", member.name), span);
                let public = declared
                    .iter()
                    .filter(|(_, d)| d.is_pub)
                    .map(|(name, _)| name.as_str());
                if let Some(similar) = closest(&member.name, public) {
                    diagnostic = diagnostic.with_help(format!("did you mean `{alias}.{similar}`?"));
                }
                self.diagnostics.push(diagnostic);
                None
            }
        }
    }

    // -- items ------------------------------------------------------------------------------

    fn item(&mut self, item: &mut Item) {
        self.scopes.clear();
        self.type_params.clear();
        for attr in &mut item.attrs {
            self.scopes.push(HashSet::new());
            for arg in &mut attr.args {
                self.expr(&mut arg.value);
            }
            self.scopes.pop();
        }
        match &mut item.kind {
            ItemKind::Fn(decl) => {
                self.rename_own(&mut decl.name.name);
                self.fn_decl(decl);
            }
            ItemKind::ExternFn { decl, .. } => {
                self.rename_own(&mut decl.name.name);
                self.fn_decl(decl);
            }
            ItemKind::Struct(decl) | ItemKind::Class(decl) => {
                self.rename_own(&mut decl.name.name);
                self.type_params.push(generic_names(&decl.generics));
                self.generics(&mut decl.generics);
                for ty in &mut decl.implements {
                    self.ty(ty);
                }
                for member in &mut decl.members {
                    self.member_decl(member);
                }
                self.type_params.pop();
            }
            ItemKind::Enum(decl) => {
                self.rename_own(&mut decl.name.name);
                self.type_params.push(generic_names(&decl.generics));
                self.generics(&mut decl.generics);
                for variant in &mut decl.variants {
                    for field in &mut variant.fields {
                        self.ty(&mut field.ty);
                        if let Some(default) = &mut field.default {
                            self.scopes.push(HashSet::new());
                            self.expr(default);
                            self.scopes.pop();
                        }
                    }
                }
                for method in &mut decl.methods {
                    self.member_decl(method);
                }
                self.type_params.pop();
            }
            ItemKind::Interface(decl) => {
                self.rename_own(&mut decl.name.name);
                self.type_params.push(generic_names(&decl.generics));
                self.generics(&mut decl.generics);
                for method in &mut decl.methods {
                    self.fn_decl(method);
                }
                self.type_params.pop();
            }
            ItemKind::Const(decl) => {
                if let PatternKind::Name(name) = &mut decl.pattern.kind {
                    self.rename_own(name);
                }
                if let Some(ty) = &mut decl.ty {
                    self.ty(ty);
                }
                self.scopes.push(HashSet::new());
                self.expr(&mut decl.value);
                self.scopes.pop();
            }
            ItemKind::Import(_) => {}
        }
    }

    fn generics(&mut self, generics: &mut [GenericParam]) {
        for param in generics {
            if let Some(bound) = &mut param.bound {
                self.ty(bound);
            }
        }
    }

    fn member_decl(&mut self, member: &mut Member) {
        for attr in &mut member.attrs {
            for arg in &mut attr.args {
                self.scopes.push(HashSet::new());
                self.expr(&mut arg.value);
                self.scopes.pop();
            }
        }
        match &mut member.kind {
            MemberKind::Field(field) => {
                self.ty(&mut field.ty);
                if let Some(default) = &mut field.default {
                    self.scopes.push(HashSet::new());
                    self.expr(default);
                    self.scopes.pop();
                }
            }
            MemberKind::Method(decl) => self.fn_decl(decl),
            MemberKind::Init { params, body } => {
                self.scopes.push(HashSet::new());
                self.params(params);
                self.block_in_scope(body);
                self.scopes.pop();
            }
            MemberKind::Deinit(body) => self.block(body),
        }
    }

    /// A function or method: its parameters are variables of its body. Its own name is not renamed here.
    fn fn_decl(&mut self, decl: &mut FnDecl) {
        self.type_params.push(generic_names(&decl.generics));
        self.generics(&mut decl.generics);
        self.scopes.push(HashSet::new());
        self.params(&mut decl.params);
        if let Some(ret) = &mut decl.ret {
            self.ty(ret);
        }
        match &mut decl.body {
            Some(FnBody::Block(block)) => self.block_in_scope(block),
            Some(FnBody::Expr(expr)) => self.expr(expr),
            None => {}
        }
        self.scopes.pop();
        self.type_params.pop();
    }

    fn params(&mut self, params: &mut [Param]) {
        for param in params.iter_mut() {
            self.ty(&mut param.ty);
            if let Some(default) = &mut param.default {
                self.expr(default);
            }
            let name = param.name.name.clone();
            self.declare(&name);
        }
    }

    // -- types ------------------------------------------------------------------------------

    fn ty(&mut self, ty: &mut TypeExpr) {
        match &mut ty.kind {
            TypeKind::Named { path, args } => {
                for arg in args.iter_mut() {
                    self.ty(arg);
                }
                let head = path[0].name.clone();
                if self.is_type_param(&head) {
                    return;
                }
                if path.len() >= 2 && self.aliases.contains_key(head.as_str()) {
                    let span = Span::new(path[0].span.start, path[1].span.end);
                    let member = path[1].clone();
                    if let Some(name) = self.member(&head, &member, span) {
                        path.splice(0..2, [Ident { name, span }]);
                    }
                } else if path.len() == 1 {
                    let name = path[0].name.clone();
                    if !self.outside(&name, ty.span, "E0204", "type") {
                        self.rename_own(&mut path[0].name);
                    }
                }
            }
            TypeKind::Optional(inner)
            | TypeKind::Fallible(inner)
            | TypeKind::List(inner)
            | TypeKind::Pointer(inner) => self.ty(inner),
            TypeKind::Array { elem, .. } => self.ty(elem),
            TypeKind::Tuple(items) => {
                for item in items {
                    self.ty(item);
                }
            }
            TypeKind::Fn { params, ret } => {
                for param in params {
                    self.ty(param);
                }
                if let Some(ret) = ret {
                    self.ty(ret);
                }
            }
        }
    }

    // -- statements -------------------------------------------------------------------------

    fn block(&mut self, block: &mut Block) {
        self.scopes.push(HashSet::new());
        self.block_in_scope(block);
        self.scopes.pop();
    }

    /// The statements of a block whose scope the caller has made (a function's, with its parameters).
    fn block_in_scope(&mut self, block: &mut Block) {
        for stmt in &mut block.stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        match &mut stmt.kind {
            StmtKind::Let(decl) => self.let_decl(decl),
            StmtKind::Fn(decl) => {
                self.fn_decl(decl);
                // Visible after its declaration, like a `let`.
                let name = decl.name.name.clone();
                self.declare(&name);
            }
            StmtKind::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            StmtKind::Expr(expr) | StmtKind::Defer(expr) => self.expr(expr),
            StmtKind::Return(value) | StmtKind::Break(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            StmtKind::For {
                pattern,
                iter,
                body,
            } => {
                self.expr(iter);
                self.scopes.push(HashSet::new());
                self.pattern(pattern);
                self.block_in_scope(body);
                self.scopes.pop();
            }
        }
    }

    fn let_decl(&mut self, decl: &mut LetDecl) {
        if let Some(ty) = &mut decl.ty {
            self.ty(ty);
        }
        // The value comes before the name: `let x = x + 1` reads the old `x`.
        self.expr(&mut decl.value);
        if let Some(else_block) = &mut decl.else_block {
            self.block(else_block);
        }
        self.pattern(&mut decl.pattern);
    }

    // -- patterns ---------------------------------------------------------------------------

    /// Renames the paths in a pattern and declares the variables it binds in the current scope.
    fn pattern(&mut self, pattern: &mut Pattern) {
        match &mut pattern.kind {
            PatternKind::Wildcard => {}
            PatternKind::Name(name) => {
                let name = name.clone();
                self.declare(&name);
            }
            PatternKind::Path(path) => self.pattern_path(path),
            PatternKind::Variant { path, fields } => {
                self.pattern_path(path);
                for field in fields {
                    self.pattern(field);
                }
            }
            PatternKind::Literal(expr) => self.expr(expr),
            PatternKind::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            PatternKind::Tuple(items) | PatternKind::Or(items) => {
                for item in items {
                    self.pattern(item);
                }
            }
        }
    }

    /// `Shape.Circle` or `api.Shape.Circle`: the enum is an item, the variant is not. `Circle(r)` alone names a
    /// variant of the enum being matched, so it is left as it is.
    fn pattern_path(&mut self, path: &mut Vec<Ident>) {
        if path.len() < 2 {
            return;
        }
        let head = path[0].name.clone();
        if self.aliases.contains_key(head.as_str()) {
            let span = Span::new(path[0].span.start, path[1].span.end);
            let member = path[1].clone();
            if let Some(name) = self.member(&head, &member, span) {
                path.splice(0..2, [Ident { name, span }]);
            }
        } else {
            let span = path[0].span;
            if !self.outside(&head, span, "E0204", "type") {
                self.rename_own(&mut path[0].name);
            }
        }
    }

    // -- expressions ------------------------------------------------------------------------

    fn expr(&mut self, expr: &mut Expr) {
        match &mut expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Duration(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::None
            | ExprKind::SelfValue => {}
            ExprKind::Str(segments) => {
                for segment in segments {
                    if let StrSegment::Interp(inner) = segment {
                        self.expr(inner);
                    }
                }
            }
            ExprKind::Name(name) => {
                if !self.is_local(name) {
                    let span = expr.span;
                    let n = name.clone();
                    if !self.outside(&n, span, "E0203", "name") {
                        self.rename_own(name);
                    }
                }
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    self.expr(key);
                    self.expr(value);
                }
            }
            ExprKind::Unary { expr: inner, .. } => self.expr(inner),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Call { callee, args } => {
                self.expr(callee);
                for arg in args {
                    self.expr(&mut arg.value);
                }
            }
            ExprKind::Field {
                expr: inner,
                name,
                optional,
            } => {
                if let ExprKind::Name(base) = &inner.kind
                    && !*optional
                    && !self.is_local(base)
                {
                    let base = base.clone();
                    let member = name.clone();
                    let span = expr.span;
                    if self.aliases.contains_key(base.as_str()) {
                        if let Some(joined) = self.member(&base, &member, span) {
                            expr.kind = ExprKind::Name(joined);
                        }
                        return;
                    }
                    if !self.own.contains_key(&base)
                        && self.std_names.contains(base.as_str())
                        && !self.std_imported.contains(&base)
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0203",
                                format!("unknown name `{base}`"),
                                inner.span,
                            )
                            .with_help(format!(
                                "to use the standard library module, write `import std.{base}`"
                            )),
                        );
                        return;
                    }
                }
                self.expr(inner);
            }
            ExprKind::Index { expr: inner, items } => {
                self.expr(inner);
                for item in items {
                    self.expr(item);
                }
            }
            ExprKind::Slice {
                expr: inner,
                start,
                end,
            } => {
                self.expr(inner);
                if let Some(start) = start {
                    self.expr(start);
                }
                if let Some(end) = end {
                    self.expr(end);
                }
            }
            ExprKind::Try(inner) | ExprKind::Spawn(inner) | ExprKind::Await(inner) => {
                self.expr(inner)
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.scopes.push(HashSet::new());
                match cond {
                    Condition::Expr(expr) => self.expr(expr),
                    Condition::Let { pattern, value } => {
                        self.expr(value);
                        self.pattern(pattern);
                    }
                }
                self.block_in_scope(then_block);
                self.scopes.pop();
                if let Some(else_branch) = else_branch {
                    self.expr(else_branch);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.scopes.push(HashSet::new());
                    self.pattern(&mut arm.pattern);
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&mut arm.body);
                    self.scopes.pop();
                }
            }
            ExprKind::Lambda { params, body } => {
                self.scopes.push(HashSet::new());
                for param in params.iter_mut() {
                    if let Some(ty) = &mut param.ty {
                        self.ty(ty);
                    }
                    let name = param.name.name.clone();
                    self.declare(&name);
                }
                self.expr(body);
                self.scopes.pop();
            }
            ExprKind::Block(block)
            | ExprKind::Loop(block)
            | ExprKind::Scope(block)
            | ExprKind::Unsafe(block) => self.block(block),
        }
    }
}

fn generic_names(generics: &[GenericParam]) -> HashSet<String> {
    generics.iter().map(|g| g.name.name.clone()).collect()
}
