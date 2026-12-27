//! Graph-native file store, after the LADON file manager's model.
//!
//! State lives on nodes, relationships on edges:
//!
//! ```text
//! (Folder)-[Contains]->(Folder|File)        one parent each, so paths are walks
//! (File)-[Current]->(Version)-[Previous]->(Version)-> ...
//! (Version)-[Content]->(Blob)               equal content shares one blob
//! (File)-[Tagged]->(Tag)    (File)-[Refers]->(File)
//! (Reading)-[Suggests {weight}]->(Word)     what the input method has learned
//! (root)-[Opens]->(File)                    documents open in the editor
//! ```
//!
//! Every change is one [`Tx`]: a list of node and edge deltas applied whole or
//! not at all.  The encoded transactions form a hash-chained ledger, and that
//! ledger is also the on-disk format (see [`volume`]).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod graph;
mod ledger;
mod store;
pub mod volume;

pub use graph::{Delta, Graph, Node, NodeKey, NodeKind, Relation, Tx};
pub use ledger::{digest, Digest, Replay};
pub use store::{Error, Hit, Store, VersionInfo, MAX_FILE, MAX_NAME, MAX_TOTAL, ROOT, TRASH};
