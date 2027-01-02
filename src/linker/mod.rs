//! Makes an executable without a linker.
//!
//! `build.rs` compiles the runtime to a finished executable, which is a part of the
//! compiler. It contains a table: a mark, the place of the program's code, which is
//! still missing there, the address of `py_raised`, and those of the functions that
//! programs can call. So all that is left to do is to add the sections of the object file
//! with the program to a copy of it, and to fill in the addresses on both sides.
//!
//! `pe.rs` does that for Windows, and `elf.rs` for Linux.

mod elf;
mod pe;

use crate::codegen::{ENTRY, RAISED};
use object::read::{Object, ObjectSection, ObjectSymbol, RelocationTarget};
use object::{RelocationFlags, SectionIndex, SectionKind, SymbolIndex};
use std::collections::HashMap;

/// The finished runtime.
pub struct Ready {
    pub plain: &'static [u8],
    /// The variant for `--check`.
    pub checked: &'static [u8],
    mark: &'static [u8; 16],
    names: &'static [&'static str],
}

/// Missing on systems where `rustc` still has to link programs.
pub const READY: Option<Ready> = include!(concat!(env!("OUT_DIR"), "/ready.rs"));

type Result<T> = std::result::Result<T, String>;

/// Where things are in the table, after the mark.
const START: usize = 16;
const ADDRESSES: usize = 24;

/// The program as an executable.
pub fn link(ready: &Ready, object: &[u8], check: bool) -> Result<Vec<u8>> {
    let image = if check { ready.checked } else { ready.plain };
    let table = image.windows(16).position(|bytes| bytes == ready.mark).ok_or("the prepared runtime has no table")?;
    let object = object::File::parse(object).map_err(|e| e.to_string())?;
    let program = Program::read(object)?;
    let names = || [RAISED].into_iter().chain(ready.names.iter().copied());
    if image.starts_with(b"\x7fELF") { elf::link(image, table, names(), program) } else { pe::link(image, table, names(), program) }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Code,
    Constants,
    Variables,
}

/// A section to add. `size` can be larger than the data, and the rest is 0.
struct Section {
    kind: Kind,
    data: Vec<u8>,
    size: u32,
    /// Where it will be in memory. All such places are counted from the start of the
    /// executable, as systems load it to different addresses.
    at: u32,
}

struct Program<'d> {
    object: object::File<'d>,
    sections: Vec<Section>,
    /// Where the sections of the object file are in those.
    places: HashMap<SectionIndex, (usize, u32)>,
}

impl<'d> Program<'d> {
    /// Joins the sections of each kind.
    fn read(object: object::File<'d>) -> Result<Program<'d>> {
        let (mut sections, mut places) = (Vec::new(), HashMap::new());
        for kind in [Kind::Constants, Kind::Code, Kind::Variables] {
            let mut section = Section { kind, data: Vec::new(), size: 0, at: 0 };
            for part in object.sections().filter(|part| part.size() > 0) {
                let own = match part.kind() {
                    SectionKind::Text => Kind::Code,
                    SectionKind::ReadOnlyData | SectionKind::ReadOnlyString => Kind::Constants,
                    SectionKind::Data | SectionKind::UninitializedData => Kind::Variables,
                    // Tables of the object file itself, such as its names.
                    _ => continue,
                };
                if own != kind {
                    continue;
                }
                let start = section.size.next_multiple_of(part.align().max(1) as u32);
                let data = part.data().map_err(|e| e.to_string())?;
                if !data.is_empty() {
                    section.data.resize(start as usize, 0);
                    section.data.extend(data);
                }
                section.size = start + part.size() as u32;
                places.insert(part.index(), (sections.len(), start));
            }
            if section.size > 0 {
                sections.push(section);
            }
        }
        Ok(Program { object, sections, places })
    }

    /// Puts the sections one after the other, from `end` on. Returns where the last one ends.
    fn place(&mut self, mut end: u32, step: u32) -> u32 {
        for section in &mut self.sections {
            section.at = end.next_multiple_of(step);
            end = section.at + section.size;
        }
        end
    }

    /// Where a symbol is, which the runtime can have.
    fn find(&self, known: &HashMap<&str, u64>, symbol: SymbolIndex) -> Result<u64> {
        let symbol = self.object.symbol_by_index(symbol).map_err(|e| e.to_string())?;
        let name = symbol.name().map_err(|e| e.to_string())?;
        if let Some(address) = known.get(name) {
            return Ok(*address);
        }
        let place = symbol.section_index().and_then(|section| self.places.get(&section));
        let (section, start) = place.ok_or_else(|| format!("the runtime has no '{name}'"))?;
        Ok(self.sections[*section].at as u64 + *start as u64 + symbol.address())
    }

    /// Where the code of the program starts.
    fn start(&self) -> Result<u64> {
        let entry = self.object.symbols().find(|symbol| symbol.name() == Ok(ENTRY)).ok_or("the program has no start")?;
        self.find(&HashMap::new(), entry.index())
    }

    /// Fills in the addresses. Returns the places of those that are absolute, which count
    /// from `base`.
    fn fill_in(&mut self, known: &HashMap<&str, u64>, base: u64) -> Result<Vec<u32>> {
        let (mut absolute, mut changes) = (Vec::new(), Vec::new());
        for part in self.object.sections() {
            let Some((section, start)) = self.places.get(&part.index()) else { continue };
            let data = &self.sections[*section].data;
            for (offset, relocation) in part.relocations() {
                let RelocationTarget::Symbol(symbol) = relocation.target() else { return Err("an unknown kind of address".into()) };
                let at = *start as usize + offset as usize;
                let here = self.sections[*section].at as u64 + at as u64;
                let target = self.find(known, symbol)?;
                let distance = |added: i64| {
                    let distance = i32::try_from(target as i64 + added - here as i64).map_err(|_| "the program is too large")?;
                    Ok::<_, String>(distance.to_le_bytes().to_vec())
                };
                let value = match relocation.flags() {
                    RelocationFlags::Coff { typ: object::pe::IMAGE_REL_AMD64_ADDR64 } => {
                        absolute.push(here as u32);
                        target.wrapping_add(number::<8>(data, at)?).wrapping_add(base).to_le_bytes().to_vec()
                    }
                    RelocationFlags::Coff { typ: object::pe::IMAGE_REL_AMD64_REL32 } => distance(number::<4>(data, at)? as i32 as i64 - 4)?,
                    RelocationFlags::Elf { r_type: object::elf::R_X86_64_PC32 | object::elf::R_X86_64_PLT32 } => distance(relocation.addend())?,
                    // `mov register, [address of the target]` can calculate the address instead,
                    // as the target is in the same executable: `lea register, [target]`.
                    RelocationFlags::Elf { r_type: object::elf::R_X86_64_GOTPCREL | object::elf::R_X86_64_GOTPCRELX | object::elf::R_X86_64_REX_GOTPCRELX }
                        if at >= 2 && data.get(at - 2) == Some(&0x8B) && data[at - 1] & 0xC7 == 0x05 =>
                    {
                        changes.push((*section, at - 2, vec![0x8D]));
                        distance(relocation.addend())?
                    }
                    flags => return Err(format!("an unknown kind of address: {flags:?}")),
                };
                changes.push((*section, at, value));
            }
        }
        for (section, at, value) in changes {
            put(&mut self.sections[section].data, at, &value)?;
        }
        Ok(absolute)
    }
}

/// Reads a number with `N` bytes.
fn number<const N: usize>(data: &[u8], at: usize) -> Result<u64> {
    let bytes = data.get(at..at + N).ok_or("the prepared runtime is damaged")?;
    Ok(bytes.iter().rev().fold(0, |all, byte| all << 8 | *byte as u64))
}

fn put(data: &mut [u8], at: usize, value: &[u8]) -> Result<()> {
    data.get_mut(at..at + value.len()).ok_or("an address is outside of its section")?.copy_from_slice(value);
    Ok(())
}
