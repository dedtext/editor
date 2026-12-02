//! The fields of a file's structure, such as the chunks of a PNG and the members of each chunk.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::Source;

/// Reads the fields inside the bytes of a field.
#[derive(Clone)]
struct Members(Arc<Read>);

type Read = dyn Fn(&mut Source, Range<u64>) -> Vec<Field> + Send + Sync;

impl std::fmt::Debug for Members {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Members")
    }
}

/// A named span of a file's bytes and the fields inside it.
#[derive(Clone, Debug, Default)]
pub struct Field {
    pub name: String,
    /// Plain words for a field whose spec names it by an identifier, such as `Entry` for `e_entry`.
    pub label: String,
    /// What the bytes mean, such as `640` or `13 bytes`.
    pub value: String,
    pub range: Range<u64>,
    /// The fields inside it, in order and apart from each other.
    pub children: Vec<Field>,
    /// Whether the count of a parse has the field and those inside it.
    pub(crate) in_count: bool,
    /// Reads the children of a field that has not read them yet.
    members: Option<Members>,
}

impl Field {
    pub fn new(name: impl Into<String>, value: impl Into<String>, range: Range<u64>) -> Field {
        Field {
            name: name.into(),
            label: String::new(),
            value: value.into(),
            range,
            children: Vec::new(),
            in_count: false,
            members: None,
        }
    }

    /// Picks the label of the field if it has one, or else its name.
    pub fn title(&self) -> &str {
        if self.label.is_empty() { &self.name } else { &self.label }
    }

    /// Sets the plain words that stand before its name.
    pub fn labeled(self, label: impl Into<String>) -> Field {
        Field { label: label.into(), ..self }
    }

    /// Sets the fields inside it.
    pub fn with(self, children: Vec<Field>) -> Field {
        Field { children, ..self }
    }

    /// Leaves the fields inside it for [`Field::load`] to read with `members`.
    pub(crate) fn lazy(
        self,
        members: impl Fn(&mut Source, Range<u64>) -> Vec<Field> + Send + Sync + 'static,
    ) -> Field {
        Field { members: Some(Members(Arc::new(members))), ..self }
    }

    /// Whether the fields inside it are still to be read.
    pub fn is_unread(&self) -> bool {
        self.members.is_some()
    }

    /// Reads the fields inside a field that [`Field::is_unread`] from the file at `path`.
    pub fn load(&self, path: &Path) -> Vec<Field> {
        let source = self.members.as_ref().zip(Source::open(path));
        let read = source.map(|(Members(read), mut source)| read(&mut source, self.range.clone()));
        read.unwrap_or_default()
    }

    /// Puts `children` inside the unread field at `path`.
    pub fn fill(&mut self, path: &[usize], children: Vec<Field>) {
        let field = path.iter().try_fold(self, |field, &k| field.children.get_mut(k));
        if let Some(field) = field.filter(|field| field.is_unread()) {
            (field.children, field.members) = (children, None);
        }
    }

    /// Walks down `path` to a field.
    ///
    /// Each step of the path is a child's place at its level.
    ///
    /// A place past the children stops the walk at the field above it.
    pub fn at(&self, path: &[usize]) -> &Field {
        path.iter()
            .try_fold(self, |field, &k| field.children.get(k).ok_or(field))
            .unwrap_or_else(|f| f)
    }

    /// Walks down to the deepest field whose bytes contain the byte at `at`.
    ///
    /// The path is empty where the byte is in none of the children.
    pub fn path_to(&self, at: u64) -> Vec<usize> {
        let mut path = Vec::new();
        let mut field = self;
        while let Some(k) = field.child_at(at) {
            path.push(k);
            field = &field.children[k];
        }
        path
    }

    /// Locates the child whose bytes contain the byte at `at`.
    fn child_at(&self, at: u64) -> Option<usize> {
        let k = self.children.partition_point(|child| child.range.end <= at);
        self.children.get(k).filter(|child| child.range.contains(&at)).map(|_| k)
    }

    /// Walks down to the field that a selection is in.
    ///
    /// The field is the deepest whose bytes are those of `selection`, or else the deepest that contains `head`.
    pub fn focus(&self, selection: &Range<u64>, head: u64) -> Vec<usize> {
        let path = self.path_to(selection.start);
        let exact = (0..=path.len()).rev().find(|&n| self.at(&path[..n]).range == *selection);
        match exact {
            Some(n) if n > 0 && selection.end - selection.start > 1 => path[..n].to_vec(),
            _ => self.path_to(head),
        }
    }

    /// Lists the fields on `path` from the first level down.
    pub fn trail(&self, path: &[usize]) -> Vec<&Field> {
        (1..=path.len()).map(|n| self.at(&path[..n])).collect()
    }

    /// Finds the children that overlap `range`.
    pub fn children_in(&self, range: Range<u64>) -> &[Field] {
        let first = self.children.partition_point(|child| child.range.end <= range.start);
        let last = self.children.partition_point(|child| child.range.start < range.end);
        &self.children[first..last.max(first)]
    }
}
