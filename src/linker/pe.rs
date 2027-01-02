//! Executables for Windows.

use super::{number, put, Kind, Program, Result, ADDRESSES, START};
use std::collections::HashMap;

/// What the headers say.
struct Headers {
    /// Where the header starts, and the table of sections.
    start: usize,
    sections: usize,
    count: usize,
    base: u64,
    section_step: u32,
    file_step: u32,
}

impl Headers {
    fn read(image: &[u8]) -> Result<Headers> {
        let start = number::<4>(image, 0x3C)? as usize;
        let count = number::<2>(image, start + 6)? as usize;
        let sections = start + 24 + number::<2>(image, start + 20)? as usize;
        let section_step = number::<4>(image, start + 24 + 32)? as u32;
        let file_step = number::<4>(image, start + 24 + 36)? as u32;
        Ok(Headers { start, sections, count, base: number::<8>(image, start + 24 + 24)?, section_step, file_step })
    }

    /// The size in memory, the place in memory, the size in the file and the place there.
    fn section(&self, image: &[u8], i: usize) -> Result<[u32; 4]> {
        let value = |k: usize| number::<4>(image, self.sections + 40 * i + 8 + 4 * k).map(|value| value as u32);
        Ok([value(0)?, value(1)?, value(2)?, value(3)?])
    }

    /// Where something in memory is in the file, or the other way round.
    fn translate(&self, image: &[u8], at: u32, from_file: bool) -> Result<u32> {
        for i in 0..self.count {
            let [_, memory, size, file] = self.section(image, i)?;
            let (from, to) = if from_file { (file, memory) } else { (memory, file) };
            if at >= from && at - from < size {
                return Ok(at - from + to);
            }
        }
        Err("the prepared runtime has no such place".into())
    }
}

pub(super) fn link<'n>(image: &[u8], table: usize, names: impl Iterator<Item = &'n str>, mut program: Program) -> Result<Vec<u8>> {
    let headers = Headers::read(image)?;
    let mut known = HashMap::new();
    for (i, name) in names.enumerate() {
        known.insert(name, number::<8>(image, table + ADDRESSES + 8 * i)?.wrapping_sub(headers.base));
    }
    let mut end = 0;
    for i in 0..headers.count {
        let [size, memory, in_file, _] = headers.section(image, i)?;
        end = end.max(memory + size.max(in_file));
    }
    let end = program.place(end, headers.section_step);
    let mut absolute = program.fill_in(&known, headers.base)?;

    let mut image = image.to_vec();
    let distance = program.start()?.wrapping_sub(headers.translate(&image, table as u32, true)? as u64);
    put(&mut image, table + START, &distance.to_le_bytes())?;

    // Windows adapts absolute addresses to where it loads the program. The list of their
    // places replaces the one of the runtime, and contains it.
    let directory = headers.start + 24 + 112 + 8 * 5;
    let (old, size) = (number::<4>(&image, directory)? as u32, number::<4>(&image, directory + 4)? as usize);
    let old = headers.translate(&image, old, false)? as usize;
    let mut list = image.get(old..old + size).ok_or("the prepared runtime is damaged")?.to_vec();
    absolute.sort();
    for page in absolute.chunk_by(|a, b| a >> 12 == b >> 12) {
        // Each block has an even number of entries.
        let count = page.len().next_multiple_of(2);
        list.extend((page[0] & !0xFFF).to_le_bytes());
        list.extend((8 + 2 * count as u32).to_le_bytes());
        page.iter().for_each(|at| list.extend((0xA000 | (at & 0xFFF) as u16).to_le_bytes()));
        list.resize(list.len() + 2 * (count - page.len()), 0);
    }
    let at = end.next_multiple_of(headers.section_step);
    put(&mut image, directory, &at.to_le_bytes())?;
    put(&mut image, directory + 4, &(list.len() as u32).to_le_bytes())?;

    let mut added = Vec::new();
    for section in &program.sections {
        let (name, flags) = match section.kind {
            Kind::Code => (b".natrix\0", 0x6000_0020u32),
            Kind::Constants => (b".const\0\0", 0x4000_0040),
            Kind::Variables => (b".global\0", 0xC000_0040),
        };
        added.push((name, flags, &section.data, section.size, section.at));
    }
    added.push((b".places\0", 0x4200_0040, &list, list.len() as u32, at));
    if headers.sections + 40 * (headers.count + added.len()) > headers.section(&image, 0)?[3] as usize {
        return Err("the prepared runtime has no room for more sections".into());
    }
    put(&mut image, headers.start + 6, &((headers.count + added.len()) as u16).to_le_bytes())?;
    let end = (at + list.len() as u32).next_multiple_of(headers.section_step);
    put(&mut image, headers.start + 24 + 56, &end.to_le_bytes())?;
    // The checksum only matters for drivers.
    put(&mut image, headers.start + 24 + 64, &[0; 4])?;
    for (i, (name, flags, data, size, at)) in added.into_iter().enumerate() {
        image.resize(image.len().next_multiple_of(headers.file_step as usize), 0);
        let length = data.len().next_multiple_of(headers.file_step as usize);
        let start = if length == 0 { 0 } else { image.len() };
        let mut header = name.to_vec();
        [size, at, length as u32, start as u32, 0, 0, 0, flags].iter().for_each(|value| header.extend(value.to_le_bytes()));
        put(&mut image, headers.sections + 40 * (headers.count + i), &header)?;
        image.extend(data);
        image.resize(image.len() - data.len() + length, 0);
    }
    Ok(image)
}
