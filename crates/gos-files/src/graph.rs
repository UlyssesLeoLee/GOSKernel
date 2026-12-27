//! The graph itself: nodes, typed edges, and deltas over them.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeKey(pub u32);

macro_rules! byte_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum $name { $($variant = $value),+ }

        impl $name {
            pub fn from_byte(byte: u8) -> Option<Self> {
                match byte { $($value => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

byte_enum!(NodeKind { Folder = 1, File = 2, Version = 3, Blob = 4, Tag = 5, Reading = 6, Word = 7 });
byte_enum!(Relation {
    Contains = 1, Current = 2, Previous = 3, Content = 4, Tagged = 5, Refers = 6, Suggests = 7,
    Opens = 8,
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    /// File or folder name, tag, reading, word; for a version, why it was made.
    pub name: String,
    /// Seconds on the wall clock, 0 when the clock was unknown.
    pub time: u64,
    /// Blob: the content.  Version: its number.  Otherwise unused.
    pub number: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delta {
    AddNode(NodeKey, Node),
    Rename(NodeKey, String),
    /// Removes the node and every edge touching it.
    DropNode(NodeKey),
    /// Adds the edge, or changes the weight of an existing one.
    SetEdge(NodeKey, Relation, NodeKey, u32),
    CutEdge(NodeKey, Relation, NodeKey),
}

/// One atomic change.
pub type Tx = Vec<Delta>;

type EdgeKey = (NodeKey, Relation, NodeKey);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    nodes: BTreeMap<NodeKey, Node>,
    out: BTreeMap<EdgeKey, u32>,
    /// The same edges keyed by target.
    into: BTreeSet<EdgeKey>,
}

const FIRST: NodeKey = NodeKey(0);
const LAST: NodeKey = NodeKey(u32::MAX);

impl Graph {
    pub fn node(&self, key: NodeKey) -> Option<&Node> {
        self.nodes.get(&key)
    }

    pub fn nodes(&self) -> impl DoubleEndedIterator<Item = (NodeKey, &Node)> {
        self.nodes.iter().map(|(k, n)| (*k, n))
    }

    pub fn edges(&self) -> impl Iterator<Item = (NodeKey, Relation, NodeKey, u32)> + '_ {
        self.out.iter().map(|(&(from, rel, to), &weight)| (from, rel, to, weight))
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn edge_count(&self) -> usize {
        self.out.len()
    }

    pub fn weight(&self, from: NodeKey, rel: Relation, to: NodeKey) -> Option<u32> {
        self.out.get(&(from, rel, to)).copied()
    }

    pub fn targets(&self, from: NodeKey, rel: Relation) -> impl Iterator<Item = NodeKey> + '_ {
        self.out.range((from, rel, FIRST)..=(from, rel, LAST)).map(|(&(_, _, to), _)| to)
    }

    pub fn sources(&self, to: NodeKey, rel: Relation) -> impl Iterator<Item = NodeKey> + '_ {
        self.into.range((to, rel, FIRST)..=(to, rel, LAST)).map(|&(_, _, from)| from)
    }

    pub fn target(&self, from: NodeKey, rel: Relation) -> Option<NodeKey> {
        self.targets(from, rel).next()
    }

    pub fn source(&self, to: NodeKey, rel: Relation) -> Option<NodeKey> {
        self.sources(to, rel).next()
    }

    pub fn last_key(&self) -> u32 {
        self.nodes.keys().next_back().map_or(0, |k| k.0)
    }

    /// Would every delta apply, in order?
    pub fn accepts(&self, tx: &[Delta]) -> bool {
        let (mut added, mut dropped) = (BTreeSet::new(), BTreeSet::new());
        for delta in tx {
            let live = |key: &NodeKey| {
                added.contains(key) || (self.nodes.contains_key(key) && !dropped.contains(key))
            };
            let ok = match delta {
                Delta::AddNode(key, _) => !self.nodes.contains_key(key) && !added.contains(key),
                Delta::Rename(key, _) | Delta::DropNode(key) => live(key),
                Delta::SetEdge(from, _, to, _) => live(from) && live(to),
                Delta::CutEdge(from, _, to) => live(from) && live(to),
            };
            if !ok {
                return false;
            }
            match delta {
                Delta::AddNode(key, _) => drop(added.insert(*key)),
                Delta::DropNode(key) => {
                    added.remove(key);
                    dropped.insert(*key);
                }
                _ => {}
            }
        }
        true
    }

    /// Apply a transaction whole, or change nothing and return `false`.
    pub fn apply(&mut self, tx: &[Delta]) -> bool {
        if !self.accepts(tx) {
            return false;
        }
        for delta in tx {
            match delta {
                Delta::AddNode(key, node) => drop(self.nodes.insert(*key, node.clone())),
                Delta::Rename(key, name) => {
                    if let Some(node) = self.nodes.get_mut(key) {
                        node.name = name.clone();
                    }
                }
                Delta::DropNode(key) => {
                    self.nodes.remove(key);
                    self.drop_edges(*key);
                }
                Delta::SetEdge(from, rel, to, weight) => {
                    self.out.insert((*from, *rel, *to), *weight);
                    self.into.insert((*to, *rel, *from));
                }
                Delta::CutEdge(from, rel, to) => {
                    self.out.remove(&(*from, *rel, *to));
                    self.into.remove(&(*to, *rel, *from));
                }
            }
        }
        true
    }

    fn drop_edges(&mut self, key: NodeKey) {
        let lowest = (key, Relation::Contains, FIRST);
        let highest = (key, Relation::Opens, LAST);
        let outgoing: Vec<EdgeKey> = self.out.range(lowest..=highest).map(|(k, _)| *k).collect();
        let incoming: Vec<EdgeKey> = self.into.range(lowest..=highest).copied().collect();
        for (from, rel, to) in outgoing.into_iter().chain(incoming.into_iter().map(|(t, r, f)| (f, r, t))) {
            self.out.remove(&(from, rel, to));
            self.into.remove(&(to, rel, from));
        }
    }

    /// Transactions that rebuild this graph from nothing.
    pub fn snapshot(&self) -> impl Iterator<Item = Tx> + '_ {
        let nodes = self.nodes.iter().map(|(k, n)| alloc::vec![Delta::AddNode(*k, n.clone())]);
        let edges = self.out.iter().map(|(&(f, r, t), &w)| alloc::vec![Delta::SetEdge(f, r, t, w)]);
        nodes.chain(edges)
    }
}
