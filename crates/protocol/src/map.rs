use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read};

pub const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_RECORDS: usize = 262_144;
const MAX_STAGE_VISITS: usize = 65_536;
const MAX_OUTPUT_NAME_BYTES: usize = 1024 * 1024;

#[derive(Debug, Default, PartialEq)]
pub struct MapFile {
    pub cells: Vec<Cell>,
}

#[derive(Debug, PartialEq)]
pub struct Cell {
    pub name: String,
    pub pads: Vec<Pad>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pad {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

impl MapFile {
    pub fn cell(&self, name: &str) -> Option<&Cell> {
        self.cells
            .iter()
            .find(|cell| cell.name.eq_ignore_ascii_case(name))
    }

    pub fn read(bytes: &[u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid map file");
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        let header = bytes.get(..8).ok_or_else(invalid)?;
        let mut decompressed = Vec::new();
        let body = match &header[..3] {
            b"FWS" => &bytes[8..],
            b"CWS" => {
                flate2::read::ZlibDecoder::new(&bytes[8..])
                    .take(MAX_BYTES as u64 + 1)
                    .read_to_end(&mut decompressed)?;
                &decompressed[..]
            }
            _ => return Err(invalid()),
        };
        if body.len() > MAX_BYTES {
            return Err(invalid());
        }
        timeline(body).ok_or_else(invalid)
    }
}

fn timeline(body: &[u8]) -> Option<MapFile> {
    let bits = body.first()? >> 3;
    let mut r = Reader::at(body, (5 + 4 * bits as usize).div_ceil(8) + 4);
    // SymbolClass tags can follow the placements they describe.
    let pad_ids = pad_symbols(r.clone())?;
    let mut cells = Vec::new();
    let mut names = HashSet::new();
    let mut label: Option<&str> = None;
    let mut stage = BTreeMap::<u16, Instance>::new();
    let mut visits_left = MAX_STAGE_VISITS;
    let mut name_bytes_left = MAX_OUTPUT_NAME_BYTES;
    loop {
        let (tag, data) = r.tag()?;
        match tag {
            0 => break,
            1 => {
                let Some(name) = label.take() else { continue };
                if !names.insert(name) {
                    continue;
                }
                if names.len() > 4096 {
                    return None;
                }
                visits_left = visits_left.checked_sub(stage.len())?;
                name_bytes_left = name_bytes_left.checked_sub(name.len())?;
                let mut pads = Vec::new();
                for object in stage.values() {
                    if object.name.is_empty() || !pad_ids.contains(&object.id) {
                        continue;
                    }
                    if pads.len() >= 64 {
                        return None;
                    }
                    name_bytes_left = name_bytes_left.checked_sub(object.name.len())?;
                    let (x, y) = object.position;
                    pads.push(Pad {
                        name: object.name.to_owned(),
                        x,
                        y,
                    });
                }
                cells.push(Cell {
                    name: name.to_owned(),
                    pads,
                });
            }
            43 => {
                let name = Reader::at(data, 0).cstr()?;
                label = (!name.is_empty()).then_some(name);
            }
            26 | 70 => place(&mut stage, data, tag == 70)?,
            5 => {
                stage.remove(&Reader::at(data, 2).u16()?);
            }
            28 => {
                stage.remove(&Reader::at(data, 0).u16()?);
            }
            _ => {}
        }
    }
    Some(MapFile { cells })
}

fn pad_symbols(mut tags: Reader<'_>) -> Option<HashSet<u16>> {
    let mut ids = HashSet::new();
    let mut records_left = MAX_RECORDS;
    loop {
        records_left = records_left.checked_sub(1)?;
        let (tag, data) = tags.tag()?;
        match tag {
            0 => return Some(ids),
            76 => {}
            _ => continue,
        }
        let mut symbols = Reader::at(data, 0);
        let count = symbols.u16()?;
        records_left = records_left.checked_sub(count as usize)?;
        for _ in 0..count {
            let id = symbols.u16()?;
            let class = symbols.cstr()?;
            if id != 0 && is_pad_class(class) {
                ids.insert(id);
            }
        }
    }
}

fn is_pad_class(name: &str) -> bool {
    let class = name
        .rsplit_once("::")
        .or_else(|| name.rsplit_once('.'))
        .map_or(name, |(_, class)| class);
    class
        .strip_prefix("Pad_")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Default)]
struct Instance<'a> {
    id: u16,
    name: &'a str,
    position: (i32, i32),
}

fn place<'a>(stage: &mut BTreeMap<u16, Instance<'a>>, data: &'a [u8], three: bool) -> Option<()> {
    let mut r = Reader::at(data, 0);
    let flags = r.u8()?;
    let flags2 = if three { r.u8()? } else { 0 };
    let depth = r.u16()?;
    let moving = flags & 1 != 0;
    let has_character = flags & 2 != 0;
    if flags2 & 8 != 0 || (flags2 & 16 != 0 && !has_character) {
        r.cstr()?;
    }
    let object = if has_character {
        let object = stage.entry(depth).or_default();
        object.id = r.u16()?;
        object.name = "";
        if !moving {
            object.position = (0, 0);
        }
        object
    } else if moving {
        let Some(object) = stage.get_mut(&depth) else {
            return Some(());
        };
        object
    } else {
        return None;
    };
    if flags & 4 != 0 {
        object.position = r.translation()?;
    }
    if flags & 8 != 0 {
        r.color_transform()?;
    }
    if flags & 16 != 0 {
        r.u16()?;
    }
    if flags & 32 != 0 {
        object.name = r.cstr()?;
    }
    Some(())
}

#[derive(Clone)]
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn at(data: &'a [u8], at: usize) -> Self {
        Reader { data, at }
    }

    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(out)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }

    fn tag(&mut self) -> Option<(u16, &'a [u8])> {
        let tag = self.u16()?;
        let len = if tag & 63 == 63 {
            self.u32()? as usize
        } else {
            (tag & 63) as usize
        };
        Some((tag >> 6, self.bytes(len)?))
    }

    fn cstr(&mut self) -> Option<&'a str> {
        let rest = self.data.get(self.at..)?;
        let end = rest.iter().position(|b| *b == 0)?;
        self.at += end + 1;
        std::str::from_utf8(&rest[..end]).ok()
    }

    fn translation(&mut self) -> Option<(i32, i32)> {
        let mut bits = Bits::at(self);
        if bits.read(1)? == 1 {
            let n = bits.read(5)?;
            bits.read(2 * n)?;
        }
        if bits.read(1)? == 1 {
            let n = bits.read(5)?;
            bits.read(2 * n)?;
        }
        let n = bits.read(5)?;
        let x = bits.signed(n)?;
        let y = bits.signed(n)?;
        self.at = bits.end();
        Some((x / 20, y / 20))
    }

    fn color_transform(&mut self) -> Option<()> {
        let mut bits = Bits::at(self);
        let add = bits.read(1)?;
        let multiply = bits.read(1)?;
        let n = bits.read(4)?;
        bits.read(4 * n * (add + multiply))?;
        self.at = bits.end();
        Some(())
    }
}

struct Bits<'a> {
    data: &'a [u8],
    bit: usize,
}

impl<'a> Bits<'a> {
    fn at(r: &Reader<'a>) -> Self {
        Bits {
            data: r.data,
            bit: r.at * 8,
        }
    }

    fn read(&mut self, n: u32) -> Option<u32> {
        let mut value: u64 = 0;
        for _ in 0..n {
            let byte = self.data.get(self.bit / 8)?;
            value = (value << 1) | u64::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        u32::try_from(value & 0xffff_ffff).ok()
    }

    fn signed(&mut self, n: u32) -> Option<i32> {
        let value = self.read(n)?;
        Some(if n > 0 && n < 32 && value >> (n - 1) & 1 == 1 {
            (value as i64 - (1i64 << n)) as i32
        } else {
            value as i32
        })
    }

    fn end(&self) -> usize {
        self.bit.div_ceil(8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn swf(tags: &[(u16, &[u8])]) -> Vec<u8> {
        let mut file = b"FWS\x0a\0\0\0\0\0\0\x18".to_vec();
        let frames = tags.iter().filter(|(kind, _)| *kind == 1).count() as u16;
        file.extend(frames.to_le_bytes());
        for &(kind, data) in tags {
            file.extend(((kind << 6) | data.len().min(63) as u16).to_le_bytes());
            if data.len() >= 63 {
                file.extend((data.len() as u32).to_le_bytes());
            }
            file.extend(data);
        }
        file.extend([0, 0]);
        let size = file.len() as u32;
        file[4..8].copy_from_slice(&size.to_le_bytes());
        file
    }

    #[test]
    fn labels_keep_only_named_pad_symbols_present_on_their_frame() {
        let file = swf(&[
            (43, b"Enter\0"),
            (26, b"\x22\x04\0\x01\0LeftDown\0"),
            (26, b"\x22\x02\0\x02\0Spawn\0"),
            (26, b"\x22\x03\0\x03\0Right\0"),
            (26, b"\x22\x01\0\x04\0Stairs\0"),
            (
                76,
                b"\x03\0\x01\0map.fla.Pad_73\0\x02\0Pad_\0\x03\0Pad_7x\0",
            ),
            (76, b"\x01\0\x04\0map::Pad_1\0"),
            (1, &[]),
            (28, b"\x01\0"),
            (5, b"\x01\0\x04\0"),
            (43, b"r2\0"),
            (1, &[]),
        ]);
        let mut encoded =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoded.write_all(&file[8..]).unwrap();
        let mut compressed = file[..8].to_vec();
        compressed[0] = b'C';
        compressed.extend(encoded.finish().unwrap());
        for file in [file, compressed] {
            let map = MapFile::read(&file).unwrap();
            let pads = &map.cell("enter").unwrap().pads;
            assert_eq!(
                pads.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                ["Stairs", "LeftDown"]
            );
            assert!(map.cell("r2").unwrap().pads.is_empty());
        }
        assert!(MapFile::read(b"FWS\x0a\0\0\0\0").is_err());
    }

    #[test]
    fn missing_symbols_leave_cells_without_pads() {
        let file = swf(&[(43, b"Enter\0"), (26, b"\x22\x01\0\x01\0Spawn\0"), (1, &[])]);
        assert!(MapFile::read(&file).unwrap().cells[0].pads.is_empty());
    }

    #[test]
    fn repeated_pads_count_toward_the_total_name_limit() {
        let mut place = b"\x22\x01\0\x01\0".to_vec();
        place.extend(std::iter::repeat_n(b'x', MAX_OUTPUT_NAME_BYTES / 2 + 1));
        place.push(0);
        let file = swf(&[
            (76, b"\x01\0\x01\0Pad_1\0"),
            (26, &place),
            (43, b"a\0"),
            (1, &[]),
            (43, b"b\0"),
            (1, &[]),
        ]);
        assert_eq!(
            MapFile::read(&file).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn replacements_change_the_symbol_and_clear_the_name_but_keep_the_transform() {
        let file = swf(&[
            (76, b"\x01\0\x01\0Pad_3\0"),
            (70, b"\x22\x10\x01\0\x01\0Start\0"),
            (26, b"\x05\x01\0\x13\x38\x46\0"),
            (43, b"a\0"),
            (1, &[]),
            (26, b"\x03\x01\0\x02\0"),
            (26, b"\x21\x01\0Spawn\0"),
            (43, b"b\0"),
            (1, &[]),
            (70, b"\x03\x08\x01\0Clip\0\x01\0"),
            (43, b"c\0"),
            (1, &[]),
            (70, b"\x21\x10\x01\0Bitmap\0End\0"),
            (43, b"d\0"),
            (1, &[]),
        ]);
        let map = MapFile::read(&file).unwrap();
        let pad = |name: &str| Pad {
            name: name.into(),
            x: -10,
            y: 7,
        };
        assert_eq!(map.cell("a").unwrap().pads, [pad("Start")]);
        assert!(map.cell("b").unwrap().pads.is_empty());
        assert!(map.cell("c").unwrap().pads.is_empty());
        assert_eq!(map.cell("d").unwrap().pads, [pad("End")]);
    }
}
