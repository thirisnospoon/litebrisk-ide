//! The entries as a tree, made of their names.

use crate::{Entry, Kind};
use std::collections::HashMap;

/// Folders deeper than this are one name with slashes: nobody opens a thousand levels.
const MAX_DEPTH: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub depth: usize,
    /// Its entry; None for a folder that is only named in others.
    pub entry: Option<usize>,
    pub dir: bool,
    children: Vec<usize>,
}

/// The nodes by number; 0 is the archive itself.
#[derive(Clone, Debug)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

impl Tree {
    /// `entry` of a node counts in `entries`.
    pub fn new(entries: &[Entry]) -> Tree {
        let node = |name: &str, depth, entry, dir| Node { name: name.to_string(), depth, entry, dir, children: Vec::new() };
        let mut t = Tree { nodes: vec![node("", 0, None, true)] };
        let mut dirs: HashMap<(usize, String), usize> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            // `/etc/x` and `./x` stand under `etc` and at the top; `..` stays as a name.
            let parts: Vec<&str> = e.name.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
            let deep = parts.len().min(MAX_DEPTH);
            let mut names: Vec<String> = parts[..deep].iter().map(|s| s.to_string()).collect();
            if parts.len() > deep {
                names[deep - 1] = parts[deep - 1..].join("/");
            }
            let Some(last) = names.pop() else { continue };
            let mut at = 0;
            for name in names {
                at = t.dir(&mut dirs, at, name);
            }
            if e.kind == Kind::Dir {
                let d = t.dir(&mut dirs, at, last);
                t.nodes[d].entry = Some(i);
            } else {
                t.add(at, node(&last, 0, Some(i), false));
            }
        }
        // Folders first, then by name.
        for i in 0..t.nodes.len() {
            let mut c = std::mem::take(&mut t.nodes[i].children);
            c.sort_by_cached_key(|c| (!t.nodes[*c].dir, t.nodes[*c].name.to_lowercase(), *c));
            t.nodes[i].children = c;
        }
        t
    }

    fn add(&mut self, parent: usize, mut n: Node) -> usize {
        n.depth = self.nodes[parent].depth + 1;
        self.nodes.push(n);
        let id = self.nodes.len() - 1;
        self.nodes[parent].children.push(id);
        id
    }

    fn dir(&mut self, dirs: &mut HashMap<(usize, String), usize>, parent: usize, name: String) -> usize {
        if let Some(d) = dirs.get(&(parent, name.clone())) {
            return *d;
        }
        let id = self.add(parent, Node { name: name.clone(), depth: 0, entry: None, dir: true, children: Vec::new() });
        dirs.insert((parent, name), id);
        id
    }

    /// The nodes in view, from the top, with those of folders for which `open` says true.
    pub fn rows(&self, open: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.nodes[0].children.iter().rev().copied().collect();
        while let Some(i) = stack.pop() {
            out.push(i);
            if self.nodes[i].dir && open(i) {
                stack.extend(self.nodes[i].children.iter().rev());
            }
        }
        out
    }

    /// Folders to open at the start: down the only one there is (`package-1.0/…`).
    pub fn first_open(&self) -> Vec<usize> {
        let (mut out, mut at) = (Vec::new(), 0);
        while let [only] = self.nodes[at].children[..] {
            if !self.nodes[only].dir {
                break;
            }
            out.push(only);
            at = only;
        }
        out
    }
}
