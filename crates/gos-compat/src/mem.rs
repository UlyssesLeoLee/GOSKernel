//! One program's address space: which ranges exist, and pages given out only
//! when they are first touched.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

pub const PAGE: u64 = 4096;
/// Programs live below this: one top-level page-table slot of their own.
pub const TOP: u64 = 1 << 39;
/// Nothing is mapped below, so that null pointers with small offsets fault.
pub const BOTTOM: u64 = 0x1_0000;
/// Where mappings go that do not ask for an address.
const FREE_FROM: u64 = 0x20_0000_0000;

/// The list of ranges is the kernel's memory, so it has an end.
const MOST_AREAS: usize = 1 << 15;

pub const READ: u8 = 1;
pub const WRITE: u8 = 2;
pub const EXEC: u8 = 4;

/// The pages behind an address space.  The kernel implements it with page
/// tables, a test with a map of arrays.
pub trait Space {
    /// The page at `va` if it is mapped.
    fn page(&mut self, va: u64) -> Option<&mut [u8; PAGE as usize]>;
    /// Map a zeroed page.  `None` when memory has run out.
    fn map(&mut self, va: u64, access: u8) -> Option<&mut [u8; PAGE as usize]>;
    fn protect(&mut self, va: u64, access: u8);
    fn unmap(&mut self, va: u64);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    end: u64,
    access: u8,
}

/// An address the program may not use that way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault;

pub struct Memory<S> {
    pub space: S,
    areas: BTreeMap<u64, Area>,
    pages: BTreeSet<u64>,
    limit: usize,
}

pub fn page_of(va: u64) -> u64 {
    va & !(PAGE - 1)
}

/// `[start, end)` widened to whole pages, if it lies within a program's range.
fn span(start: u64, len: u64) -> Option<(u64, u64)> {
    let end = start.checked_add(len)?.checked_next_multiple_of(PAGE)?;
    (start >= BOTTOM && end <= TOP && len > 0).then_some((page_of(start), end))
}

impl<S: Space> Memory<S> {
    /// `limit` is the most pages the program can fill.
    pub fn new(space: S, limit: usize) -> Self {
        Memory { space, areas: BTreeMap::new(), pages: BTreeSet::new(), limit }
    }

    pub fn resident(&self) -> usize {
        self.pages.len()
    }

    fn area(&self, va: u64) -> Option<Area> {
        self.areas.range(..=va).next_back().map(|(_, a)| *a).filter(|a| va < a.end)
    }

    pub fn is_free(&self, start: u64, len: u64) -> bool {
        span(start, len).is_some_and(|(start, end)| {
            self.areas.range(..end).next_back().is_none_or(|(_, a)| a.end <= start)
        })
    }

    /// Start of a free range of `len` bytes.
    pub fn find(&self, len: u64, align: u64) -> Option<u64> {
        let mut at = FREE_FROM.next_multiple_of(align);
        for (&start, area) in self.areas.range(FREE_FROM..) {
            if at.checked_add(len)? <= start {
                break;
            }
            at = at.max(area.end).next_multiple_of(align);
        }
        self.is_free(at, len).then_some(at)
    }

    /// Make a range usable, replacing whatever was there.
    pub fn map(&mut self, start: u64, len: u64, access: u8) -> Option<()> {
        let (start, end) = span(start, len)?;
        if self.areas.len() >= MOST_AREAS {
            return None;
        }
        self.unmap(start, len);
        self.areas.insert(start, Area { end, access });
        Some(())
    }

    /// Cut areas so that none crosses `at`.
    fn split(&mut self, at: u64) {
        if let Some((_, area)) = self.areas.range_mut(..at).next_back() {
            if area.end > at {
                let rest = *area;
                area.end = at;
                self.areas.insert(at, rest);
            }
        }
    }

    pub fn unmap(&mut self, start: u64, len: u64) {
        let Some((start, end)) = span(start, len) else { return };
        self.split(start);
        self.split(end);
        while let Some(at) = self.areas.range(start..end).next().map(|(&a, _)| a) {
            self.areas.remove(&at);
        }
        self.drop_pages(start, end);
    }

    /// Give the pages back but keep the range; they read as zero again.
    pub fn discard(&mut self, start: u64, len: u64) {
        if let Some((start, end)) = span(start, len) {
            self.drop_pages(start, end);
        }
    }

    fn drop_pages(&mut self, start: u64, end: u64) {
        while let Some(va) = self.pages.range(start..end).next().copied() {
            self.pages.remove(&va);
            self.space.unmap(va);
        }
    }

    /// Fails if part of the range is not mapped.
    pub fn protect(&mut self, start: u64, len: u64, access: u8) -> Option<()> {
        let (start, end) = span(start, len)?;
        let mut at = start;
        while at < end {
            at = self.area(at)?.end;
        }
        if self.areas.len() >= MOST_AREAS {
            return None;
        }
        self.split(start);
        self.split(end);
        for (_, area) in self.areas.range_mut(start..end) {
            area.access = access;
        }
        for &va in self.pages.range(start..end) {
            self.space.protect(va, access);
        }
        Some(())
    }

    /// Range and access around an address.
    pub fn query(&self, va: u64) -> (u64, u64, Option<u8>) {
        match self.areas.range(..=va).next_back() {
            Some((&start, a)) if va < a.end => (start, a.end, Some(a.access)),
            before => {
                let start = before.map_or(0, |(_, a)| a.end);
                (start, self.areas.range(va..).next().map_or(TOP, |(&s, _)| s), None)
            }
        }
    }

    pub fn clear(&mut self) {
        self.areas.clear();
        self.drop_pages(0, TOP);
    }

    /// The page holding `va`, mapped if need be.
    fn touch(&mut self, va: u64, need: u8) -> Result<&mut [u8; PAGE as usize], Fault> {
        let area = self.area(va).ok_or(Fault)?;
        if area.access & need != need {
            return Err(Fault);
        }
        let va = page_of(va);
        if self.pages.contains(&va) {
            return self.space.page(va).ok_or(Fault);
        }
        if self.pages.len() >= self.limit {
            return Err(Fault);
        }
        let page = self.space.map(va, area.access).ok_or(Fault)?;
        self.pages.insert(va);
        Ok(page)
    }

    /// A page fault in the program.  True if it can go on.
    pub fn fault(&mut self, va: u64, need: u8) -> bool {
        // A page that is there and allows the access cannot have faulted.
        !self.pages.contains(&page_of(va)) && self.touch(va, need).is_ok()
    }

    pub fn is_full(&self) -> bool {
        self.pages.len() >= self.limit
    }

    fn each(&mut self, va: u64, len: usize, need: u8, mut f: impl FnMut(&mut [u8], usize)) -> Result<(), Fault> {
        let mut done = 0;
        while done < len {
            let at = va.checked_add(done as u64).ok_or(Fault)?;
            let offset = (at % PAGE) as usize;
            let part = (PAGE as usize - offset).min(len - done);
            f(&mut self.touch(at, need)?[offset..offset + part], done);
            done += part;
        }
        Ok(())
    }

    pub fn read(&mut self, va: u64, out: &mut [u8]) -> Result<(), Fault> {
        self.each(va, out.len(), READ, |page, at| out[at..at + page.len()].copy_from_slice(page))
    }

    pub fn write(&mut self, va: u64, data: &[u8]) -> Result<(), Fault> {
        self.each(va, data.len(), WRITE, |page, at| page.copy_from_slice(&data[at..at + page.len()]))
    }

    /// Write whatever the protection says: for loaders.
    pub fn poke(&mut self, va: u64, data: &[u8]) -> Result<(), Fault> {
        self.each(va, data.len(), 0, |page, at| page.copy_from_slice(&data[at..at + page.len()]))
    }

    pub fn fill(&mut self, va: u64, len: u64, byte: u8) -> Result<(), Fault> {
        self.each(va, usize::try_from(len).map_err(|_| Fault)?, WRITE, |page, _| page.fill(byte))
    }

    /// At most `len` bytes; the length comes from the program, so it is only
    /// trusted as far as there are pages.
    pub fn bytes(&mut self, va: u64, len: u64) -> Result<Vec<u8>, Fault> {
        let len = usize::try_from(len).map_err(|_| Fault)?;
        let mut out = Vec::new();
        self.each(va, len, READ, |page, _| out.extend_from_slice(page))?;
        Ok(out)
    }

    fn array<const N: usize>(&mut self, va: u64) -> Result<[u8; N], Fault> {
        let mut out = [0; N];
        self.read(va, &mut out).map(|()| out)
    }

    pub fn u8(&mut self, va: u64) -> Result<u8, Fault> {
        self.array::<1>(va).map(|b| b[0])
    }

    pub fn u16(&mut self, va: u64) -> Result<u16, Fault> {
        self.array(va).map(u16::from_le_bytes)
    }

    pub fn u32(&mut self, va: u64) -> Result<u32, Fault> {
        self.array(va).map(u32::from_le_bytes)
    }

    pub fn u64(&mut self, va: u64) -> Result<u64, Fault> {
        self.array(va).map(u64::from_le_bytes)
    }

    pub fn put_u16(&mut self, va: u64, v: u16) -> Result<(), Fault> {
        self.write(va, &v.to_le_bytes())
    }

    pub fn put_u32(&mut self, va: u64, v: u32) -> Result<(), Fault> {
        self.write(va, &v.to_le_bytes())
    }

    pub fn put_u64(&mut self, va: u64, v: u64) -> Result<(), Fault> {
        self.write(va, &v.to_le_bytes())
    }

    /// Bytes up to a zero, at most a megabyte.
    pub fn cstr(&mut self, va: u64) -> Result<Vec<u8>, Fault> {
        let mut out = Vec::new();
        loop {
            let at = va.checked_add(out.len() as u64).ok_or(Fault)?;
            let offset = (at % PAGE) as usize;
            let page = &self.touch(at, READ)?[offset..];
            if let Some(end) = page.iter().position(|&b| b == 0) {
                out.extend_from_slice(&page[..end]);
                return Ok(out);
            }
            out.extend_from_slice(page);
            if out.len() > 1 << 20 {
                return Err(Fault);
            }
        }
    }

    pub fn string(&mut self, va: u64) -> Result<String, Fault> {
        self.cstr(va).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// UTF-16 units up to a zero.
    pub fn wide(&mut self, va: u64) -> Result<Vec<u16>, Fault> {
        let mut out = Vec::new();
        loop {
            match self.u16(va + 2 * out.len() as u64)? {
                0 => return Ok(out),
                _ if out.len() > 1 << 19 => return Err(Fault),
                unit => out.push(unit),
            }
        }
    }

    pub fn wide_string(&mut self, va: u64) -> Result<String, Fault> {
        self.wide(va).map(|w| String::from_utf16_lossy(&w))
    }

    /// Copy everything into a new space, for `fork`.
    pub fn copy_to(&mut self, space: S) -> Option<Self> {
        let mut copy = Memory { space, areas: self.areas.clone(), pages: BTreeSet::new(), limit: self.limit };
        for &va in &self.pages {
            let access = self.area(va)?.access;
            let from = *self.space.page(va)?;
            *copy.space.map(va, access)? = from;
            copy.pages.insert(va);
        }
        Some(copy)
    }
}
