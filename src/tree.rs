//! A small tree printer shared by `inspect --ast` and `inspect --hir`.
//!
//! Small nodes print on one line (`Binary(+, Name(x), Int(1))`); anything
//! holding a block, or too long for one line, prints as an indented tree.

const WIDTH: usize = 100;

pub(crate) struct Node {
    pub(crate) label: String,
    pub(crate) children: Vec<Node>,
    /// Blocks always print over several lines, and so do their parents.
    pub(crate) is_block: bool,
}

impl Node {
    pub(crate) fn leaf(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            children: Vec::new(),
            is_block: false,
        }
    }

    pub(crate) fn new(label: impl Into<String>, children: Vec<Node>) -> Self {
        Self {
            label: label.into(),
            children,
            is_block: false,
        }
    }

    pub(crate) fn inline(&self) -> Option<String> {
        if self.is_block {
            return None;
        }
        if self.children.is_empty() {
            return Some(self.label.clone());
        }
        let parts: Option<Vec<String>> = self.children.iter().map(Node::inline).collect();
        Some(format!("{}({})", self.label, parts?.join(", ")))
    }

    pub(crate) fn render(&self, indent: usize, out: &mut String) {
        if let Some(text) = self.inline()
            && indent + text.len() <= WIDTH
        {
            out.push_str(&" ".repeat(indent));
            out.push_str(&text);
            out.push('\n');
            return;
        }
        out.push_str(&" ".repeat(indent));
        out.push_str(&self.label);
        out.push('\n');
        for child in &self.children {
            child.render(indent + 2, out);
        }
    }
}

impl Node {
    /// A node that always prints over several lines, like a block of statements.
    pub(crate) fn block(label: impl Into<String>, children: Vec<Node>) -> Self {
        let mut node = Node::new(label, children);
        node.is_block = true;
        node
    }
}
