//! Templates. `{{name}}` is a value, `{{#name}}…{{/name}}` is there when the value is there, and
//! `{{^name}}…{{/name}}` when it is not. The page gives the values, already escaped.

use crate::Error;

enum Node {
    Text(&'static str),
    Value(&'static str),
    /// Continue after this many nodes if the presence of the value is not as given.
    Section(&'static str, bool, usize),
}

/// A template, cut into its parts one time.
pub struct Template(Vec<Node>);

/// Writes the value with this name, and tells if there is one. For a section it writes nothing.
pub type Values<'a> = dyn FnMut(&str, Option<&mut String>) -> Result<bool, Error> + 'a;

impl Template {
    /// Cuts the text of a template. A mistake in a template stops the program at its start.
    pub fn new(text: &'static str) -> Self {
        let mut nodes = Vec::new();
        let mut open = Vec::new();
        let mut parts = text.split("{{");
        nodes.push(Node::Text(parts.next().unwrap_or_default()));
        for part in parts {
            let (name, rest) = part.split_once("}}").expect("the marker has an end");
            match name.as_bytes().first() {
                Some(b'#' | b'^') => {
                    open.push(nodes.len());
                    nodes.push(Node::Section(&name[1..], name.starts_with('#'), 0));
                }
                Some(b'/') => {
                    let start: usize = open.pop().expect("the section has a start");
                    let length = nodes.len() - start;
                    if let Node::Section(_, _, skip) = &mut nodes[start] {
                        *skip = length;
                    }
                }
                _ => nodes.push(Node::Value(name)),
            }
            nodes.push(Node::Text(rest));
        }
        assert!(open.is_empty(), "each section has an end");
        Self(nodes)
    }

    /// Writes the page to `out`.
    pub fn render(&self, out: &mut String, values: &mut Values<'_>) -> Result<(), Error> {
        let mut at = 0;
        while let Some(node) = self.0.get(at) {
            at += 1;
            match *node {
                Node::Text(text) => out.push_str(text),
                Node::Value(name) => {
                    values(name, Some(out))?;
                }
                Node::Section(name, wanted, skip) => {
                    if values(name, None)? != wanted {
                        at += skip - 1;
                    }
                }
            }
        }
        Ok(())
    }
}
