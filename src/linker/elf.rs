//! Executables for Linux.

use super::{number, put, Kind, Program, Result, ADDRESSES, START};
use std::collections::HashMap;

const PAGE: u32 = 4096;
/// The size of an entry in the table of segments, which are the parts to load.
const ENTRY: usize = 56;

const LOAD: u32 = 1;
const DYNAMIC: u32 = 2;
const TABLE: u32 = 6;

/// What the dynamic segment says about the list of places with addresses: where it is, and
/// its size. In the list, those are marked that count from the start of the program.
const LIST: u64 = 7;
const LIST_SIZE: u64 = 8;
const RELATIVE: u64 = 8;

struct Segment {
    kind: u32,
    /// The place in the file and in memory, and the size in the file and in memory.
    file: u64,
    memory: u64,
    in_file: u64,
    size: u64,
}

fn segments(image: &[u8]) -> Result<Vec<Segment>> {
    let start = number::<8>(image, 32)? as usize;
    let one = |i: usize| {
        let at = start + ENTRY * i;
        let value = |k: usize| number::<8>(image, at + 8 * k);
        Ok(Segment { kind: number::<4>(image, at)? as u32, file: value(1)?, memory: value(2)?, in_file: value(4)?, size: value(5)? })
    };
    (0..number::<2>(image, 56)? as usize).map(one).collect()
}

/// The addresses in the table of the runtime. They are only in the list of places that
/// the system fills in when it loads the program.
fn addresses(image: &[u8], segments: &[Segment], from: u64) -> Result<HashMap<u64, u64>> {
    let in_file = |at: u64| {
        let segment = segments.iter().find(|part| part.kind == LOAD && at >= part.memory && at - part.memory < part.in_file);
        segment.map(|part| (at - part.memory + part.file) as usize).ok_or("the prepared runtime has no such place")
    };
    let dynamic = segments.iter().find(|part| part.kind == DYNAMIC).ok_or("the prepared runtime cannot be moved")?;
    let (mut list, mut size) = (0, 0);
    for at in (dynamic.file..dynamic.file + dynamic.in_file).step_by(16) {
        match number::<8>(image, at as usize)? {
            LIST => list = number::<8>(image, at as usize + 8)?,
            LIST_SIZE => size = number::<8>(image, at as usize + 8)?,
            _ => {}
        }
    }
    let list = in_file(list)?;
    let mut found = HashMap::new();
    for at in (list..list + size as usize).step_by(24) {
        let place = number::<8>(image, at)?;
        if place >= from && number::<8>(image, at + 8)? == RELATIVE {
            found.insert(place, number::<8>(image, at + 16)?);
        }
    }
    Ok(found)
}

pub(super) fn link<'n>(image: &[u8], table: usize, names: impl Iterator<Item = &'n str>, mut program: Program) -> Result<Vec<u8>> {
    let segments = segments(image)?;
    let holder = segments.iter().find(|part| part.kind == LOAD && table as u64 >= part.file && table as u64 - part.file < part.in_file);
    let table_at = holder.map(|part| table as u64 - part.file + part.memory).ok_or("the prepared runtime has no table")?;
    let found = addresses(image, &segments, table_at)?;
    let mut known = HashMap::new();
    for (i, name) in names.enumerate() {
        let address = found.get(&(table_at + (ADDRESSES + 8 * i) as u64)).ok_or_else(|| format!("the prepared runtime has no '{name}'"))?;
        known.insert(name, *address);
    }

    // The table of segments has no room for more, so a larger one goes after everything
    // else. Older versions of Linux need it at the same place in the file and in memory.
    let end = segments.iter().filter(|part| part.kind == LOAD).map(|part| part.memory + part.size).max().unwrap_or(0);
    let start = u32::try_from(end.max(image.len() as u64)).map_err(|_| "the prepared runtime is too large")?.next_multiple_of(PAGE);
    let count = segments.len() + 1 + program.sections.len();
    let length = (ENTRY * count) as u32;
    program.place(start + length, PAGE);
    if !program.fill_in(&known, 0)?.is_empty() {
        return Err("the program has an address that cannot be moved".into());
    }

    let mut image = image.to_vec();
    put(&mut image, table + START, &program.start()?.wrapping_sub(table_at).to_le_bytes())?;
    let old = number::<8>(&image, 32)? as usize;
    let mut entries: Vec<Vec<u8>> = image[old..old + ENTRY * segments.len()].chunks(ENTRY).map(<[u8]>::to_vec).collect();
    let entry = |kind: u32, flags: u32, at: u32, in_file: u32, size: u32, step: u32| {
        let mut entry = [kind.to_le_bytes(), flags.to_le_bytes()].concat();
        [at, at, at, in_file, size, step].iter().for_each(|value| entry.extend((*value as u64).to_le_bytes()));
        entry
    };
    for own in entries.iter_mut().filter(|own| own[0] as u32 == TABLE) {
        *own = entry(TABLE, 4, start, length, length, 8);
    }
    // Segments to load must be in the order of their addresses.
    let last = segments.iter().rposition(|part| part.kind == LOAD).map_or(0, |i| i + 1);
    let mut added = vec![entry(LOAD, 4, start, length, length, PAGE)];
    for section in &program.sections {
        let flags = match section.kind {
            Kind::Code => 5,
            Kind::Constants => 4,
            Kind::Variables => 6,
        };
        added.push(entry(LOAD, flags, section.at, section.data.len() as u32, section.size, PAGE));
    }
    entries.splice(last..last, added);
    image.resize(start as usize, 0);
    image.extend(entries.concat());
    for section in program.sections.iter().filter(|section| !section.data.is_empty()) {
        image.resize(section.at as usize, 0);
        image.extend(&section.data);
    }
    put(&mut image, 32, &(start as u64).to_le_bytes())?;
    put(&mut image, 56, &(count as u16).to_le_bytes())?;
    Ok(image)
}
