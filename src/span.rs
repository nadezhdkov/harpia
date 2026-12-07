//! Source positions: byte spans and the file they point into.

/// A half-open byte range `start..end` into a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// One file of a program made of several (see `SourceFile::merged`).
#[derive(Debug, Clone, PartialEq)]
pub struct FilePart {
    /// The path as the user would see it in an error message.
    pub name: String,
    /// Where the file's text starts and ends in the merged text.
    pub start: usize,
    pub end: usize,
    /// The module the file belongs to: empty for the program's entry file, else the module's name
    /// (`api` for `import ./api`). A folder is one module of several files.
    pub module: String,
    /// What each `import ./path` of the file names: the alias written in the file, and the module.
    pub imports: Vec<(String, String)>,
}

/// A source file with a line index, used to turn byte offsets into line:column.
///
/// A program of several files is one `SourceFile` too: the files' texts one after the other, each ending in a
/// line break, so every `Span` is an offset into `text` and means one place. `parts` says which file is where;
/// it is empty for a program of a single file.
#[derive(Clone)]
pub struct SourceFile {
    pub name: String,
    pub text: String,
    pub parts: Vec<FilePart>,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        for (i, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            name: name.into(),
            text,
            parts: Vec::new(),
            line_starts,
        }
    }

    /// A program of several files. `text` already holds them one after the other, as `parts` says.
    pub fn merged(name: impl Into<String>, text: String, parts: Vec<FilePart>) -> Self {
        let mut file = Self::new(name, text);
        file.parts = parts;
        file
    }

    /// The file that holds `offset`, when the program has several.
    pub fn part_at(&self, offset: usize) -> Option<&FilePart> {
        self.parts
            .iter()
            .find(|p| p.start <= offset && offset <= p.end)
    }

    /// The name of the file that holds `offset`, for error messages.
    pub fn name_at(&self, offset: usize) -> &str {
        self.part_at(offset).map_or(&self.name, |p| &p.name)
    }

    /// The text of the file that holds `offset` (all the text for a program of one file).
    pub fn text_at(&self, offset: usize) -> &str {
        match self.part_at(offset) {
            Some(part) => &self.text[part.start..part.end],
            None => &self.text,
        }
    }

    fn line_index(&self, offset: usize) -> usize {
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
    }

    /// 1-based line and column in the file that holds `offset` (columns count characters, not bytes).
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let line = self.line_index(offset);
        let first = self.part_at(offset).map_or(0, |p| self.line_index(p.start));
        let start = self.line_starts[line];
        let col = self.text[start..offset].chars().count() + 1;
        (line - first + 1, col)
    }

    /// The text of the line that holds `offset`, without its line break.
    pub fn line_text_at(&self, offset: usize) -> &str {
        let line = self.line_index(offset);
        let start = self.line_starts[line];
        let end = match self.line_starts.get(line + 1) {
            Some(&next) => next - 1,
            None => self.text.len(),
        };
        self.text[start..end].trim_end_matches('\r')
    }

    /// The text of a 1-based line of a program of one file, without its line break.
    pub fn line_text(&self, line: usize) -> &str {
        self.line_text_at(self.line_starts[line - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_column() {
        let file = SourceFile::new("t.wh", "ab\ncde\n");
        assert_eq!(file.line_col(0), (1, 1));
        assert_eq!(file.line_col(2), (1, 3));
        assert_eq!(file.line_col(3), (2, 1));
        assert_eq!(file.line_col(5), (2, 3));
        assert_eq!(file.line_text(2), "cde");
    }

    #[test]
    fn lines_of_a_merged_program_count_from_each_file() {
        let a = "fn a() {}\n";
        let b = "fn b() {}\nfn c() {}\n";
        let parts = vec![
            FilePart {
                name: "main.wh".into(),
                start: 0,
                end: a.len(),
                module: String::new(),
                imports: vec![],
            },
            FilePart {
                name: "api.wh".into(),
                start: a.len() + 1,
                end: a.len() + 1 + b.len(),
                module: "api".into(),
                imports: vec![],
            },
        ];
        let text = format!("{a}\n{b}\n");
        let file = SourceFile::merged("main.wh", text.clone(), parts);
        let c = text.find("fn c").unwrap();
        assert_eq!(file.name_at(c), "api.wh");
        assert_eq!(file.line_col(c), (2, 1));
        assert_eq!(file.line_text_at(c), "fn c() {}");
        assert_eq!(file.name_at(0), "main.wh");
        assert_eq!(file.line_col(3), (1, 4));
    }

    #[test]
    fn columns_count_characters() {
        let file = SourceFile::new("t.wh", "\"ção\" x");
        assert_eq!(file.line_col(file.text.find('x').unwrap()), (1, 7));
    }
}
