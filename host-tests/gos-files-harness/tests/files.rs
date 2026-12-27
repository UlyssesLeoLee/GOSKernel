//! gos-files: the file graph, its history, and what a disk keeps of it.

use gos_files::volume::{Disk, Volume, VolumeError, SECTOR};
use gos_files::{Error, NodeKind, Relation, Store, MAX_FILE, ROOT, TRASH};

struct Image {
    data: Vec<u8>,
    /// Writes left before the power goes out.
    budget: usize,
}

impl Image {
    fn formatted(sectors: usize) -> Self {
        let mut image = Image { data: vec![0xEE; sectors * SECTOR], budget: usize::MAX };
        Volume::format(&mut image).unwrap();
        image
    }
}

impl Disk for Image {
    fn sectors(&self) -> u32 {
        (self.data.len() / SECTOR) as u32
    }
    fn read(&mut self, lba: u32, sector: &mut [u8; SECTOR]) -> bool {
        sector.copy_from_slice(&self.data[lba as usize * SECTOR..][..SECTOR]);
        true
    }
    fn write(&mut self, lba: u32, sector: &[u8; SECTOR]) -> bool {
        if self.budget == 0 {
            return false;
        }
        self.budget -= 1;
        self.data[lba as usize * SECTOR..][..SECTOR].copy_from_slice(sector);
        true
    }
}

fn remount(disk: &mut Image) -> (Volume, Store, bool) {
    let (volume, store, damaged) = Volume::mount(disk).unwrap();
    (volume, store.expect("a store was saved"), damaged)
}

#[test]
fn paths_are_walks_over_contains_edges() {
    let mut s = Store::new();
    let docs = s.create_folder(ROOT, "文档", 1).unwrap();
    let note = s.create_file(docs, "a.txt", b"hi", 1).unwrap();
    assert_eq!(s.path(note), "/文档/a.txt");
    assert_eq!(s.resolve("/文档/a.txt"), Some(note));
    assert_eq!(s.resolve("/文档/b.txt"), None);
    assert_eq!(s.path(ROOT), "/");
    let code = s.create_folder(ROOT, "code", 1).unwrap();
    s.move_to(note, code).unwrap();
    assert_eq!(s.path(note), "/code/a.txt");
    assert_eq!(s.graph().sources(note, Relation::Contains).count(), 1, "one parent only");
    assert_eq!(s.children(ROOT).last(), Some(&TRASH));
}

#[test]
fn every_save_is_a_version_and_equal_content_is_one_blob() {
    let mut s = Store::new();
    let f = s.create_file(ROOT, "f", b"one", 10).unwrap();
    assert!(s.write(f, b"two", "编辑", 20).unwrap());
    let before = s.epoch();
    assert!(!s.write(f, b"two", "编辑", 21).unwrap(), "unchanged content records nothing");
    assert_eq!(s.epoch(), before);
    let first = s.versions(f)[1].key;
    assert!(s.restore(f, first, 30).unwrap());
    assert_eq!(s.read(f), Some(&b"one"[..]));
    let v = s.versions(f);
    assert_eq!(v.iter().map(|v| (v.number, v.time)).collect::<Vec<_>>(), [(3, 30), (2, 20), (1, 10)]);
    assert_eq!(v[0].reason, "还原自 v1");
    let blobs = s.graph().nodes().filter(|(_, n)| n.kind == NodeKind::Blob).count();
    assert_eq!(blobs, 2, "v1 and v3 share their content node");
}

#[test]
fn invalid_requests_change_nothing() {
    let mut s = Store::new();
    let a = s.create_folder(ROOT, "a", 0).unwrap();
    let b = s.create_folder(a, "b", 0).unwrap();
    let f = s.create_file(b, "f", b"", 0).unwrap();
    let (epoch, head) = (s.epoch(), s.head());
    for name in ["", " x", "x/y", "..", "a\nb", &"n".repeat(97)] {
        assert_eq!(s.create_file(ROOT, name, b"", 0), Err(Error::BadName), "{name:?}");
    }
    assert_eq!(s.create_folder(ROOT, "a", 0), Err(Error::NameTaken));
    assert_eq!(s.create_file(f, "x", b"", 0), Err(Error::NotAFolder));
    assert_eq!(s.move_to(a, b), Err(Error::WouldLoop));
    assert_eq!(s.copy_to(a, b, 0), Err(Error::WouldLoop));
    assert_eq!(s.delete(TRASH), Err(Error::Fixed));
    assert_eq!(s.rename(ROOT, "x"), Err(Error::Fixed));
    assert_eq!(s.write(a, b"", "", 0), Err(Error::NotAFile));
    assert_eq!(s.write(f, &vec![1; MAX_FILE + 1], "", 0), Err(Error::TooLarge));
    assert_eq!((s.epoch(), s.head()), (epoch, head));
}

#[test]
fn trash_keeps_history_until_emptied() {
    let mut s = Store::new();
    let (nodes, edges) = (s.graph().node_count(), s.graph().edge_count());
    let dir = s.create_folder(ROOT, "d", 0).unwrap();
    let f = s.create_file(dir, "f", b"shared", 0).unwrap();
    s.write(f, b"more", "编辑", 0).unwrap();
    let keep = s.create_file(ROOT, "keep", b"shared", 0).unwrap();
    s.toggle_tag(f, "t").unwrap();
    s.toggle_reference(keep, f).unwrap();
    s.delete(dir).unwrap();
    assert_eq!(s.path(f), "/回收站/d/f");
    assert_eq!(s.versions(f).len(), 2);
    assert_eq!(s.search("more"), [], "search skips the trash");
    assert_eq!(s.empty_trash(), 1);
    assert_eq!(s.kind(f), None);
    assert_eq!(s.read(keep), Some(&b"shared"[..]), "content still in use survives");
    assert_eq!(s.content_bytes(), 6);
    s.delete(keep).unwrap();
    s.delete(keep).unwrap();
    assert_eq!((s.graph().node_count(), s.graph().edge_count()), (nodes, edges), "nothing leaks");
    assert_eq!(s.content_bytes(), 0);
}

#[test]
fn copies_are_deep_and_names_stay_unique() {
    let mut s = Store::new();
    let d = s.create_folder(ROOT, "d", 0).unwrap();
    s.create_file(d, "x.rs", b"x", 0).unwrap();
    let copy = s.copy_to(d, ROOT, 5).unwrap();
    assert_eq!(s.path(copy), "/d (2)");
    let x = s.resolve("/d (2)/x.rs").unwrap();
    s.write(x, b"changed", "编辑", 0).unwrap();
    assert_eq!(s.read(s.resolve("/d/x.rs").unwrap()), Some(&b"x"[..]));
    let again = s.copy_to(x, d, 0).unwrap();
    assert_eq!(s.name(again), "x (2).rs");
}

#[test]
fn search_finds_names_tags_and_text() {
    let mut s = Store::new();
    let a = s.create_file(ROOT, "Readme.md", "第一行\nHello 世界\n".as_bytes(), 0).unwrap();
    let b = s.create_file(ROOT, "b", b"", 0).unwrap();
    s.toggle_tag(b, "Hello").unwrap();
    let hits = s.search("hello");
    assert_eq!((hits[0].file, hits[0].line), (b, None));
    assert_eq!((hits[1].file, hits[1].line), (a, Some(1)));
    assert_eq!(s.search("世界").len(), 1);
    assert!(s.search("").is_empty());
    assert!(!s.toggle_tag(b, "Hello").unwrap());
    assert_eq!(s.search("hello").len(), 1);
}

#[test]
fn the_disk_brings_everything_back() {
    let mut disk = Image::formatted(400);
    let (mut volume, store, _) = Volume::mount(&mut disk).unwrap();
    assert!(store.is_none());
    let mut s = Store::new();
    let f = s.create_file(ROOT, "f", b"0", 0).unwrap();
    volume.sync(&mut disk, &mut s).unwrap();
    for i in 1..20u32 {
        s.write(f, i.to_string().repeat(100).as_bytes(), "编辑", i.into()).unwrap();
        s.learn("ni", "你");
        volume.sync(&mut disk, &mut s).unwrap();
        let (_, back, damaged) = remount(&mut disk);
        assert!(!damaged);
        assert_eq!(back.graph(), s.graph());
        assert_eq!(back.head(), s.head());
    }
    let (_, mut back, _) = remount(&mut disk);
    assert_eq!(back.learned().collect::<Vec<_>>(), [("ni", "你", 19)]);
    let new = back.create_file(ROOT, "g", b"", 0).unwrap();
    assert!(s.graph().node(new).is_none(), "keys are not reused after a reboot");
}

#[test]
fn full_regions_are_compacted_and_a_full_disk_keeps_the_old_state() {
    let mut disk = Image::formatted(8 + 2 * 20);
    let mut volume = Volume::mount(&mut disk).unwrap().0;
    let mut s = Store::new();
    let f = s.create_file(ROOT, "f", b"", 0).unwrap();
    for i in 0..400 {
        s.rename(f, &format!("name{i}")).unwrap();
        volume.sync(&mut disk, &mut s).unwrap();
        assert_eq!(remount(&mut disk).1.graph(), s.graph());
    }
    let saved = s.graph().clone();
    s.write(f, &(0..30_000u32).map(|i| i as u8).collect::<Vec<_>>(), "", 0).unwrap();
    assert_eq!(volume.sync(&mut disk, &mut s), Err(VolumeError::Full));
    assert_eq!(remount(&mut disk).1.graph(), &saved);
}

/// Cut the power after every possible number of sector writes.
#[test]
fn a_crash_leaves_the_state_before_or_after() {
    for budget in 0..40 {
        let mut disk = Image::formatted(8 + 2 * 24);
        let mut volume = Volume::mount(&mut disk).unwrap().0;
        let mut s = Store::new();
        let f = s.create_file(ROOT, "f", b"", 0).unwrap();
        volume.sync(&mut disk, &mut s).unwrap();
        disk.budget = budget;
        for i in 0..6u8 {
            let before = s.graph().clone();
            s.write(f, &vec![i; 1500], "编辑", 0).unwrap();
            let result = volume.sync(&mut disk, &mut s);
            let (_, back, _) = remount(&mut disk);
            if result.is_ok() {
                assert_eq!(back.graph(), s.graph());
            } else {
                assert!(back.graph() == &before || back.graph() == s.graph(), "budget {budget}, write {i}");
                break;
            }
        }
    }
}

#[test]
fn tampering_is_detected() {
    let mut disk = Image::formatted(100);
    let mut volume = Volume::mount(&mut disk).unwrap().0;
    let mut s = Store::new();
    volume.sync(&mut disk, &mut s).unwrap();
    s.create_file(ROOT, "salary", b"100", 0).unwrap();
    volume.sync(&mut disk, &mut s).unwrap();
    let at = disk.data.windows(6).position(|w| w == b"salary").unwrap();
    disk.data[at] = b'S';
    let (_, back, damaged) = remount(&mut disk);
    assert!(damaged);
    assert_eq!(back.resolve("/Salary"), None);
    assert_eq!(back.children(ROOT), [TRASH], "the part before the damage is kept");
}

#[test]
fn foreign_disks_are_refused() {
    for fill in [0, 0xFF, 0x55] {
        let mut disk = Image { data: vec![fill; 100 * SECTOR], budget: 0 };
        assert!(matches!(Volume::mount(&mut disk), Err(VolumeError::NotGos)));
    }
    let mut disk = Image::formatted(100);
    disk.data.truncate(50 * SECTOR);
    assert!(matches!(Volume::mount(&mut disk), Err(VolumeError::NotGos)), "image cut short");
}
