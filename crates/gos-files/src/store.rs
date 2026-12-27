//! File-manager operations.  Each one builds a single transaction.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::graph::{Delta, Graph, Node, NodeKey, NodeKind, Relation, Tx};
use crate::ledger::{self, digest, Digest};

pub const ROOT: NodeKey = NodeKey(1);
pub const TRASH: NodeKey = NodeKey(2);

pub const MAX_NAME: usize = 96;
pub const MAX_FILE: usize = 256 * 1024;
/// All content together; the kernel keeps the graph in memory.
pub const MAX_TOTAL: usize = 3 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NotFound,
    NotAFolder,
    NotAFile,
    BadName,
    NameTaken,
    /// Moving a folder into itself.
    WouldLoop,
    /// The root and the trash cannot be renamed, moved or deleted.
    Fixed,
    TooLarge,
    Full,
}

impl Error {
    pub fn text(self) -> &'static str {
        match self {
            Error::NotFound => "找不到该节点",
            Error::NotAFolder => "目标不是文件夹",
            Error::NotAFile => "目标不是文件",
            Error::BadName => "名称不合法",
            Error::NameTaken => "同名文件已存在",
            Error::WouldLoop => "不能移动到自身内部",
            Error::Fixed => "系统节点不能修改",
            Error::TooLarge => "文件超过 256 KB",
            Error::Full => "存储空间已满",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionInfo {
    pub key: NodeKey,
    pub number: u32,
    pub time: u64,
    pub reason: String,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub file: NodeKey,
    /// Line of the first match in the content; `None` when the name matched.
    pub line: Option<usize>,
}

pub struct Store {
    graph: Graph,
    head: Digest,
    next: u32,
    blobs: BTreeMap<Digest, NodeKey>,
    content_bytes: usize,
    /// Encoded transactions not yet handed to the disk.
    pending: Vec<u8>,
    epoch: u64,
}

impl Store {
    /// A new store holding only the root and the trash.
    pub fn new() -> Self {
        let mut store = Self::from_graph(Graph::default(), [0; 32]);
        let folder = |name: &str| node(NodeKind::Folder, name, 0);
        store.commit(vec![
            Delta::AddNode(ROOT, folder("GOS")),
            Delta::AddNode(TRASH, folder("回收站")),
            Delta::SetEdge(ROOT, Relation::Contains, TRASH, 1),
        ]);
        store
    }

    pub fn from_graph(graph: Graph, head: Digest) -> Self {
        let blobs: BTreeMap<Digest, NodeKey> = graph
            .nodes()
            .filter(|(_, n)| n.kind == NodeKind::Blob)
            .map(|(k, n)| (digest(&n.data), k))
            .collect();
        let content_bytes = graph.nodes().map(|(_, n)| n.data.len()).sum();
        let next = graph.last_key().max(TRASH.0) + 1;
        Store { graph, head, next, blobs, content_bytes, pending: Vec::new(), epoch: 1 }
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// End of the hash chain: identifies the whole history.
    pub fn head(&self) -> Digest {
        self.head
    }

    /// Grows with every change, so views know when to rebuild.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn content_bytes(&self) -> usize {
        self.content_bytes
    }

    pub(crate) fn pending(&self) -> &[u8] {
        &self.pending
    }

    pub(crate) fn persisted(&mut self, head: Option<Digest>) {
        self.pending.clear();
        if let Some(head) = head {
            self.head = head;
        }
    }

    fn commit(&mut self, tx: Tx) {
        let applied = self.graph.apply(&tx);
        debug_assert!(applied, "store built an invalid transaction");
        if applied {
            ledger::encode(&tx, &mut self.head, &mut self.pending);
            self.epoch += 1;
        }
    }

    fn fresh(&mut self) -> NodeKey {
        self.next += 1;
        NodeKey(self.next - 1)
    }

    // ── Reading ──────────────────────────────────────────────────────────

    pub fn name(&self, key: NodeKey) -> &str {
        self.graph.node(key).map_or("", |n| &n.name)
    }

    pub fn kind(&self, key: NodeKey) -> Option<NodeKind> {
        self.graph.node(key).map(|n| n.kind)
    }

    pub fn parent(&self, key: NodeKey) -> Option<NodeKey> {
        self.graph.source(key, Relation::Contains)
    }

    /// Folders first, then by name.  The trash comes last.
    pub fn children(&self, folder: NodeKey) -> Vec<NodeKey> {
        let mut out: Vec<NodeKey> = self.graph.targets(folder, Relation::Contains).collect();
        out.sort_by_key(|&k| (k == TRASH, self.kind(k), self.name(k)));
        out
    }

    pub fn child(&self, folder: NodeKey, name: &str) -> Option<NodeKey> {
        self.graph.targets(folder, Relation::Contains).find(|&k| self.name(k) == name)
    }

    pub fn path(&self, key: NodeKey) -> String {
        let mut names = Vec::new();
        let mut at = Some(key);
        while let Some(k) = at.filter(|&k| k != ROOT) {
            names.push(self.name(k));
            at = self.parent(k);
        }
        let mut out = String::from("/");
        for (i, name) in names.iter().rev().enumerate() {
            if i > 0 {
                out.push('/');
            }
            out.push_str(name);
        }
        out
    }

    pub fn resolve(&self, path: &str) -> Option<NodeKey> {
        path.split('/').filter(|p| !p.is_empty()).try_fold(ROOT, |at, name| self.child(at, name))
    }

    pub fn is_inside(&self, key: NodeKey, folder: NodeKey) -> bool {
        let mut at = Some(key);
        while let Some(k) = at {
            if k == folder {
                return true;
            }
            at = self.parent(k);
        }
        false
    }

    pub fn read(&self, file: NodeKey) -> Option<&[u8]> {
        self.read_version(self.graph.target(file, Relation::Current)?)
    }

    pub fn read_version(&self, version: NodeKey) -> Option<&[u8]> {
        let blob = self.graph.target(version, Relation::Content)?;
        self.graph.node(blob).map(|n| n.data.as_slice())
    }

    /// Newest first.
    pub fn versions(&self, file: NodeKey) -> Vec<VersionInfo> {
        let mut out = Vec::new();
        let mut at = self.graph.target(file, Relation::Current);
        while let Some(key) = at {
            let Some(node) = self.graph.node(key) else { break };
            out.push(VersionInfo {
                key,
                number: node.number,
                time: node.time,
                reason: node.name.clone(),
                size: self.read_version(key).map_or(0, <[u8]>::len),
            });
            at = self.graph.target(key, Relation::Previous);
        }
        out
    }

    pub fn tags(&self, file: NodeKey) -> impl Iterator<Item = &str> {
        self.graph.targets(file, Relation::Tagged).map(|t| self.name(t))
    }

    /// Case-insensitive for ASCII; names first, then content.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        if query.is_empty() {
            return Vec::new();
        }
        let files = || {
            self.graph.nodes().filter(|(k, n)| {
                matches!(n.kind, NodeKind::File | NodeKind::Folder)
                    && *k != ROOT
                    && !self.is_inside(*k, TRASH)
            })
        };
        let named = |k: NodeKey, n: &Node| {
            contains_ignore_case(&n.name, query)
                || self.graph.targets(k, Relation::Tagged).any(|t| contains_ignore_case(self.name(t), query))
        };
        let mut hits: Vec<Hit> =
            files().filter(|(k, n)| named(*k, n)).map(|(file, _)| Hit { file, line: None }).collect();
        for (file, node) in files() {
            if named(file, node) {
                continue;
            }
            let text = self.read(file).and_then(|d| core::str::from_utf8(d).ok()).unwrap_or("");
            if let Some(line) = text.lines().position(|l| contains_ignore_case(l, query)) {
                hits.push(Hit { file, line: Some(line) });
            }
        }
        hits
    }

    // ── Changing ─────────────────────────────────────────────────────────

    fn check_name(&self, folder: NodeKey, name: &str, except: Option<NodeKey>) -> Result<(), Error> {
        if self.kind(folder) != Some(NodeKind::Folder) {
            return Err(Error::NotAFolder);
        }
        if name.trim() != name
            || name.is_empty()
            || name.len() > MAX_NAME
            || matches!(name, "." | "..")
            || name.contains(|c: char| c == '/' || c == '\\' || c.is_control())
        {
            return Err(Error::BadName);
        }
        match self.child(folder, name) {
            Some(other) if Some(other) != except => Err(Error::NameTaken),
            _ => Ok(()),
        }
    }

    /// `name`, or `name (2)`, `name (3)`... whichever is free; the number goes
    /// before the extension.
    pub fn free_name(&self, folder: NodeKey, name: &str) -> String {
        if self.child(folder, name).is_none() {
            return name.into();
        }
        let dot = name.rfind('.').filter(|&i| i > 0).unwrap_or(name.len());
        (2..)
            .map(|n| alloc::format!("{} ({n}){}", &name[..dot], &name[dot..]))
            .find(|n| self.child(folder, n).is_none())
            .unwrap_or_default()
    }

    pub fn create_folder(&mut self, parent: NodeKey, name: &str, time: u64) -> Result<NodeKey, Error> {
        self.check_name(parent, name, None)?;
        let key = self.fresh();
        self.commit(vec![
            Delta::AddNode(key, node(NodeKind::Folder, name, time)),
            Delta::SetEdge(parent, Relation::Contains, key, 1),
        ]);
        Ok(key)
    }

    pub fn create_file(&mut self, parent: NodeKey, name: &str, data: &[u8], time: u64) -> Result<NodeKey, Error> {
        self.check_name(parent, name, None)?;
        self.check_size(data)?;
        let key = self.fresh();
        let mut tx = vec![
            Delta::AddNode(key, node(NodeKind::File, name, time)),
            Delta::SetEdge(parent, Relation::Contains, key, 1),
        ];
        self.add_version(&mut tx, key, None, data, "创建", time);
        self.commit(tx);
        Ok(key)
    }

    fn check_size(&self, data: &[u8]) -> Result<(), Error> {
        if data.len() > MAX_FILE {
            Err(Error::TooLarge)
        } else if self.content_bytes + data.len() > MAX_TOTAL && !self.blobs.contains_key(&digest(data)) {
            Err(Error::Full)
        } else {
            Ok(())
        }
    }

    fn add_version(&mut self, tx: &mut Tx, file: NodeKey, old: Option<NodeKey>, data: &[u8], reason: &str, time: u64) {
        let hash = digest(data);
        let blob = match self.blobs.get(&hash) {
            Some(&blob) => blob,
            None => {
                let blob = self.fresh();
                tx.push(Delta::AddNode(blob, Node { data: data.into(), ..node(NodeKind::Blob, "", 0) }));
                self.blobs.insert(hash, blob);
                self.content_bytes += data.len();
                blob
            }
        };
        let version = self.fresh();
        let number = old.and_then(|v| self.graph.node(v)).map_or(1, |n| n.number + 1);
        tx.push(Delta::AddNode(version, Node { number, ..node(NodeKind::Version, reason, time) }));
        tx.push(Delta::SetEdge(version, Relation::Content, blob, 1));
        if let Some(old) = old {
            tx.push(Delta::CutEdge(file, Relation::Current, old));
            tx.push(Delta::SetEdge(version, Relation::Previous, old, 1));
        }
        tx.push(Delta::SetEdge(file, Relation::Current, version, 1));
    }

    /// Save new content as a version.  Returns `false`, and records nothing,
    /// when the content did not change.
    pub fn write(&mut self, file: NodeKey, data: &[u8], reason: &str, time: u64) -> Result<bool, Error> {
        if self.kind(file) != Some(NodeKind::File) {
            return Err(Error::NotAFile);
        }
        if self.read(file) == Some(data) {
            return Ok(false);
        }
        self.check_size(data)?;
        let mut tx = Tx::new();
        self.add_version(&mut tx, file, self.graph.target(file, Relation::Current), data, reason, time);
        self.commit(tx);
        Ok(true)
    }

    /// Bring back an old version as a new one; history is never rewritten.
    pub fn restore(&mut self, file: NodeKey, version: NodeKey, time: u64) -> Result<bool, Error> {
        let old = self.versions(file).into_iter().find(|v| v.key == version).ok_or(Error::NotFound)?;
        let data = self.read_version(version).ok_or(Error::NotFound)?.to_vec();
        self.write(file, &data, &alloc::format!("还原自 v{}", old.number), time)
    }

    fn check_movable(&self, key: NodeKey) -> Result<NodeKey, Error> {
        if key == ROOT || key == TRASH {
            return Err(Error::Fixed);
        }
        self.parent(key).ok_or(Error::NotFound)
    }

    pub fn rename(&mut self, key: NodeKey, name: &str) -> Result<(), Error> {
        let parent = self.check_movable(key)?;
        self.check_name(parent, name, Some(key))?;
        if self.name(key) != name {
            self.commit(vec![Delta::Rename(key, name.into())]);
        }
        Ok(())
    }

    pub fn move_to(&mut self, key: NodeKey, folder: NodeKey) -> Result<(), Error> {
        let parent = self.check_movable(key)?;
        if self.kind(folder) != Some(NodeKind::Folder) {
            return Err(Error::NotAFolder);
        }
        if self.is_inside(folder, key) {
            return Err(Error::WouldLoop);
        }
        if parent == folder {
            return Ok(());
        }
        let name = self.free_name(folder, self.name(key));
        let mut tx = vec![
            Delta::CutEdge(parent, Relation::Contains, key),
            Delta::SetEdge(folder, Relation::Contains, key, 1),
        ];
        if name != self.name(key) {
            tx.push(Delta::Rename(key, name));
        }
        self.commit(tx);
        Ok(())
    }

    /// Copies files and whole folders; copied files start a history of their own.
    pub fn copy_to(&mut self, key: NodeKey, folder: NodeKey, time: u64) -> Result<NodeKey, Error> {
        if key == ROOT || key == TRASH {
            return Err(Error::Fixed);
        }
        if self.is_inside(folder, key) {
            return Err(Error::WouldLoop);
        }
        let name = self.free_name(folder, self.name(key));
        match self.kind(key) {
            Some(NodeKind::File) => {
                let data = self.read(key).unwrap_or(&[]).to_vec();
                self.create_file(folder, &name, &data, time)
            }
            Some(NodeKind::Folder) => {
                let copy = self.create_folder(folder, &name, time)?;
                for child in self.children(key) {
                    self.copy_to(child, copy, time)?;
                }
                Ok(copy)
            }
            _ => Err(Error::NotFound),
        }
    }

    /// Move to the trash, or remove for good when already there.
    pub fn delete(&mut self, key: NodeKey) -> Result<(), Error> {
        self.check_movable(key)?;
        if self.is_inside(key, TRASH) {
            self.purge(&[key]);
            Ok(())
        } else {
            self.move_to(key, TRASH)
        }
    }

    /// Returns how many entries were removed.
    pub fn empty_trash(&mut self) -> usize {
        let entries = self.children(TRASH);
        self.purge(&entries);
        entries.len()
    }

    fn purge(&mut self, roots: &[NodeKey]) {
        let mut doomed = roots.to_vec();
        let mut at = 0;
        while at < doomed.len() {
            let key = doomed[at];
            at += 1;
            for rel in [Relation::Contains, Relation::Current, Relation::Previous] {
                doomed.extend(self.graph.targets(key, rel));
            }
        }
        if doomed.is_empty() {
            return;
        }
        self.commit(doomed.iter().map(|&k| Delta::DropNode(k)).collect());
        // Content and tags may be shared, so only those nobody points at go too.
        let orphans: Vec<NodeKey> = self
            .graph
            .nodes()
            .filter(|(k, n)| match n.kind {
                NodeKind::Blob => self.graph.source(*k, Relation::Content).is_none(),
                NodeKind::Tag => self.graph.source(*k, Relation::Tagged).is_none(),
                _ => false,
            })
            .map(|(k, _)| k)
            .collect();
        for &key in &orphans {
            self.content_bytes -= self.graph.node(key).map_or(0, |n| n.data.len());
        }
        self.blobs.retain(|_, key| !orphans.contains(key));
        if !orphans.is_empty() {
            self.commit(orphans.into_iter().map(Delta::DropNode).collect());
        }
    }

    fn named(&self, kind: NodeKind, name: &str) -> Option<NodeKey> {
        self.graph.nodes().find(|(_, n)| n.kind == kind && n.name == name).map(|(k, _)| k)
    }

    /// Key of the node called `name`, adding it to `tx` when there is none yet.
    fn named_or_new(&mut self, tx: &mut Tx, kind: NodeKind, name: &str) -> NodeKey {
        self.named(kind, name).unwrap_or_else(|| {
            let key = self.fresh();
            tx.push(Delta::AddNode(key, node(kind, name, 0)));
            key
        })
    }

    /// Add the tag, or take it off if the file already has it.
    pub fn toggle_tag(&mut self, file: NodeKey, tag: &str) -> Result<bool, Error> {
        if !matches!(self.kind(file), Some(NodeKind::File | NodeKind::Folder)) {
            return Err(Error::NotFound);
        }
        if tag.is_empty() || tag.len() > MAX_NAME {
            return Err(Error::BadName);
        }
        let mut tx = Tx::new();
        let key = self.named_or_new(&mut tx, NodeKind::Tag, tag);
        let on = self.graph.weight(file, Relation::Tagged, key).is_none();
        if on {
            tx.push(Delta::SetEdge(file, Relation::Tagged, key, 1));
        } else {
            tx.push(Delta::CutEdge(file, Relation::Tagged, key));
            if self.graph.sources(key, Relation::Tagged).count() == 1 {
                tx.push(Delta::DropNode(key));
            }
        }
        self.commit(tx);
        Ok(on)
    }

    /// Add or remove a reference edge between two files.
    pub fn toggle_reference(&mut self, from: NodeKey, to: NodeKey) -> Result<bool, Error> {
        if from == to || [from, to].iter().any(|&k| self.kind(k) != Some(NodeKind::File)) {
            return Err(Error::NotAFile);
        }
        let on = self.graph.weight(from, Relation::Refers, to).is_none();
        self.commit(vec![if on {
            Delta::SetEdge(from, Relation::Refers, to, 1)
        } else {
            Delta::CutEdge(from, Relation::Refers, to)
        }]);
        Ok(on)
    }

    /// Files open in the editor.
    pub fn opened(&self) -> impl Iterator<Item = NodeKey> + '_ {
        self.graph.targets(ROOT, Relation::Opens)
    }

    pub fn set_open(&mut self, file: NodeKey, open: bool) {
        if self.kind(file) == Some(NodeKind::File) && open != self.opened().any(|f| f == file) {
            self.commit(vec![if open {
                Delta::SetEdge(ROOT, Relation::Opens, file, 1)
            } else {
                Delta::CutEdge(ROOT, Relation::Opens, file)
            }]);
        }
    }

    /// Strengthen the edge from a reading to the word the user chose for it.
    pub fn learn(&mut self, reading: &str, word: &str) {
        let mut tx = Tx::new();
        let from = self.named_or_new(&mut tx, NodeKind::Reading, reading);
        let to = self.named_or_new(&mut tx, NodeKind::Word, word);
        let weight = self.graph.weight(from, Relation::Suggests, to).unwrap_or(0);
        tx.push(Delta::SetEdge(from, Relation::Suggests, to, weight.saturating_add(1)));
        self.commit(tx);
    }

    /// Every learned `(reading, word, weight)`.
    pub fn learned(&self) -> impl Iterator<Item = (&str, &str, u32)> {
        self.graph
            .edges()
            .filter(|e| e.1 == Relation::Suggests)
            .map(|(from, _, to, weight)| (self.name(from), self.name(to), weight))
    }
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

fn node(kind: NodeKind, name: &str, time: u64) -> Node {
    Node { kind, name: name.into(), time, number: 0, data: Vec::new() }
}

fn contains_ignore_case(text: &str, query: &str) -> bool {
    text.as_bytes().windows(query.len()).any(|w| w.eq_ignore_ascii_case(query.as_bytes()))
}
