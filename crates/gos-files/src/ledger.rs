//! Ledger encoding.  A record is `u32 length, payload, [u8; 32] chain hash`,
//! where the hash covers the previous record's hash and this payload.  A record
//! that was cut short, or altered, therefore ends the readable ledger.

use alloc::string::String;
use alloc::vec::Vec;
use sha2::{Digest as _, Sha256};

use crate::graph::{Delta, Graph, Node, NodeKey, NodeKind, Relation, Tx};

pub type Digest = [u8; 32];

pub fn digest(data: &[u8]) -> Digest {
    Sha256::digest(data).into()
}

fn chain(previous: &Digest, payload: &[u8]) -> Digest {
    let mut hash = Sha256::new();
    hash.update(previous);
    hash.update(payload);
    hash.finalize().into()
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
}

/// Append `tx` as a record; `head` moves to the new end of the chain.
pub fn encode(tx: &[Delta], head: &mut Digest, out: &mut Vec<u8>) {
    let start = out.len();
    out.extend([0; 4]);
    for delta in tx {
        let edge = |out: &mut Vec<u8>, from: &NodeKey, rel: &Relation, to: &NodeKey| {
            out.extend(from.0.to_le_bytes());
            out.push(*rel as u8);
            out.extend(to.0.to_le_bytes());
        };
        match delta {
            Delta::AddNode(key, node) => {
                out.push(1);
                out.extend(key.0.to_le_bytes());
                out.push(node.kind as u8);
                out.extend(node.time.to_le_bytes());
                out.extend(node.number.to_le_bytes());
                put_bytes(out, node.name.as_bytes());
                put_bytes(out, &node.data);
            }
            Delta::Rename(key, name) => {
                out.push(2);
                out.extend(key.0.to_le_bytes());
                put_bytes(out, name.as_bytes());
            }
            Delta::DropNode(key) => {
                out.push(3);
                out.extend(key.0.to_le_bytes());
            }
            Delta::SetEdge(from, rel, to, weight) => {
                out.push(4);
                edge(out, from, rel, to);
                out.extend(weight.to_le_bytes());
            }
            Delta::CutEdge(from, rel, to) => {
                out.push(5);
                edge(out, from, rel, to);
            }
        }
    }
    let length = (out.len() - start - 4) as u32;
    out[start..start + 4].copy_from_slice(&length.to_le_bytes());
    *head = chain(head, &out[start + 4..]);
    out.extend(*head);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn byte(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn key(&mut self) -> Option<NodeKey> {
        self.u32().map(NodeKey)
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()?;
        self.take(n as usize)
    }

    fn string(&mut self) -> Option<String> {
        core::str::from_utf8(self.bytes()?).ok().map(String::from)
    }
}

fn decode(payload: &[u8]) -> Option<Tx> {
    let mut r = Reader(payload);
    let mut tx = Tx::new();
    while !r.0.is_empty() {
        tx.push(match r.byte()? {
            1 => {
                let key = r.key()?;
                let kind = NodeKind::from_byte(r.byte()?)?;
                let time = u64::from_le_bytes(r.array()?);
                let number = r.u32()?;
                Delta::AddNode(key, Node { kind, time, number, name: r.string()?, data: r.bytes()?.into() })
            }
            2 => Delta::Rename(r.key()?, r.string()?),
            3 => Delta::DropNode(r.key()?),
            4 => Delta::SetEdge(r.key()?, Relation::from_byte(r.byte()?)?, r.key()?, r.u32()?),
            5 => Delta::CutEdge(r.key()?, Relation::from_byte(r.byte()?)?, r.key()?),
            _ => return None,
        });
    }
    Some(tx)
}

/// What reading a ledger produced.
#[derive(Debug)]
pub struct Replay {
    pub graph: Graph,
    pub head: Digest,
    pub records: usize,
    /// Bytes of valid ledger; anything after this is not part of it.
    pub length: usize,
    /// The ledger stopped at a damaged or unfinished record.
    pub damaged: bool,
}

/// Rebuild the graph.  A zero length word ends the ledger.
pub fn replay(bytes: &[u8], seed: Digest) -> Replay {
    let mut out = Replay { graph: Graph::default(), head: seed, records: 0, length: 0, damaged: false };
    loop {
        let mut r = Reader(&bytes[out.length..]);
        let Some(length) = r.u32() else { return out };
        if length == 0 {
            return out;
        }
        let record = r.take(length as usize).zip(r.array::<32>());
        let applied = record.and_then(|(payload, hash)| {
            (chain(&out.head, payload) == hash && out.graph.apply(&decode(payload)?)).then_some(hash)
        });
        let Some(hash) = applied else {
            out.damaged = true;
            return out;
        };
        out.head = hash;
        out.records += 1;
        out.length += 4 + length as usize + 32;
    }
}
