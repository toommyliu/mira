mod abc;

use std::collections::{BTreeMap, HashSet};

use lzma_rs::decompress::{Options, UnpackedSize};
use swf::avm2::read::Reader as AbcReader;
use swf::extensions::ReadSwfExt;
use swf::read::Reader;
use swf::{PlaceObjectAction, SwfBuf, SwfStr, Tag, TagCode};

use crate::{MapItemId, QuestId};

pub const MAX_SWF_BYTES: usize = 32 * 1024 * 1024;

struct MapBudget {
    cells: usize,
    pads: usize,
    doors: usize,
    items: usize,
    string_bytes: usize,
}

const MAP_LIMITS: MapBudget = MapBudget {
    cells: 2_048,
    pads: 8_192,
    doors: 4_096,
    items: 4_096,
    string_bytes: 2 * 1024 * 1024,
};

fn consume(remaining: &mut usize, amount: usize) -> Result<(), SwfError> {
    *remaining = remaining.checked_sub(amount).ok_or(SwfError::TooLarge)?;
    Ok(())
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SwfError {
    #[error("SWF exceeds scan limits")]
    TooLarge,
    #[error("invalid SWF")]
    Invalid,
    #[error("missing game version")]
    NoVersion,
}

pub fn valid_game_filename(name: &str) -> bool {
    valid_map_filename(name)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn valid_map_filename(name: &str) -> bool {
    name.ends_with(".swf")
        && !name.contains([':', '?', '#', '%', '\\'])
        && !name.contains(char::is_control)
        && !name.contains("..")
        && name
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".swf"))
}

fn decompress(bytes: &[u8]) -> Result<SwfBuf, SwfError> {
    let header = bytes.first_chunk::<8>().ok_or(SwfError::Invalid)?;
    let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if bytes.len() > MAX_SWF_BYTES || size > MAX_SWF_BYTES {
        return Err(SwfError::TooLarge);
    }
    if size < 8 {
        return Err(SwfError::Invalid);
    }
    if !bytes.starts_with(b"ZWS") {
        return swf::decompress_swf(bytes).map_err(|_| SwfError::Invalid);
    }

    // swf buffers LZMA output before applying the header length limit.
    let mut input = bytes.get(12..).ok_or(SwfError::Invalid)?;
    let mut plain = vec![0; size];
    plain[..8].copy_from_slice(header);
    plain[0] = b'F';
    lzma_rs::lzma_decompress_with_options(
        &mut input,
        &mut &mut plain[8..],
        &Options {
            unpacked_size: UnpackedSize::UseProvided(Some((size - 8) as u64)),
            memlimit: Some(MAX_SWF_BYTES),
            ..Options::default()
        },
    )
    .map_err(|_| SwfError::Invalid)?;
    swf::decompress_swf(plain.as_slice()).map_err(|_| SwfError::Invalid)
}

fn root_tags<'a>(
    buf: &'a SwfBuf,
    wanted: &[TagCode],
    mut visit: impl FnMut(Tag<'a>) -> Result<(), SwfError>,
) -> Result<(), SwfError> {
    let version = buf.header.version();
    let mut reader = Reader::new(&buf.data, version);
    loop {
        let start = reader.as_slice();
        let (code, length) = reader
            .read_tag_code_and_length()
            .map_err(|_| SwfError::Invalid)?;
        reader.read_slice(length).map_err(|_| SwfError::Invalid)?;
        if code == TagCode::End as u16 {
            return Ok(());
        }
        if wanted.iter().any(|&tag| tag as u16 == code) {
            let tag = Reader::new(start, version)
                .read_tag()
                .map_err(|_| SwfError::Invalid)?;
            visit(tag)?;
        }
    }
}

fn read_abc(tag: Tag<'_>) -> Option<swf::avm2::types::AbcFile> {
    let bytes = match tag {
        Tag::DoAbc(bytes) => bytes,
        Tag::DoAbc2(abc) => abc.data,
        _ => return None,
    };
    AbcReader::new(bytes).read().ok()
}

pub fn extract_game_version(bytes: &[u8]) -> Result<String, SwfError> {
    let buf = decompress(bytes)?;
    let mut version = None;
    root_tags(&buf, &[TagCode::DoAbc, TagCode::DoAbc2], |tag| {
        if version.is_none()
            && let Some(file) = read_abc(tag)
        {
            version = abc::version(&file).map(str::to_owned);
        }
        Ok(())
    })?;
    version.ok_or(SwfError::NoVersion)
}

#[derive(Debug, Default)]
pub struct MapFile {
    pub cells: Vec<Cell>,
    pub pads: Vec<Pad>,
    pub doors: Vec<Door>,
    pub items: Vec<MapItem>,
}

#[derive(Debug)]
pub struct Cell {
    pub frame: u32,
    pub name: String,
}

#[derive(Debug)]
pub struct Pad {
    pub frame: u32,
    pub name: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug)]
pub struct Door {
    pub frame: u32,
    pub id: i64,
    pub instance: String,
    pub cell: String,
    pub pad: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapItem {
    pub id: MapItemId,
    pub quest: Option<QuestId>,
}

impl MapFile {
    pub fn cell(&self, name: &str) -> Option<&Cell> {
        self.cells
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn pad(&self, cell: &str, name: &str) -> Option<&Pad> {
        let frame = self.cell(cell)?.frame;
        self.pads
            .iter()
            .find(|p| p.frame == frame && p.name.eq_ignore_ascii_case(name))
    }

    pub fn door(&self, cell: &str, id: i64) -> Option<&Door> {
        let frame = self.cell(cell)?.frame;
        let mut doors = self.doors.iter().filter(|d| d.frame == frame);
        doors.clone().find(|d| d.id == id).or_else(|| {
            doors.find(|d| d.instance.strip_prefix("ia").and_then(|s| s.parse().ok()) == Some(id))
        })
    }
}

#[derive(Default)]
struct Instance<'a> {
    symbol: u16,
    name: Option<&'a SwfStr>,
    matrix: swf::Matrix,
}

pub fn scan_map(bytes: &[u8]) -> Result<MapFile, SwfError> {
    let buf = decompress(bytes)?;
    let encoding = SwfStr::encoding_for_version(buf.header.version());
    let mut map = MapFile::default();
    let mut budget = MAP_LIMITS;
    let mut add_cell = |frame, label: &SwfStr| {
        consume(&mut budget.cells, 1)?;
        let name = label.to_str_lossy(encoding);
        consume(&mut budget.string_bytes, name.len())?;
        map.cells.push(Cell {
            frame,
            name: name.into_owned(),
        });
        Ok(())
    };
    let mut pad_symbols = HashSet::new();
    let mut document = None;
    let mut frame = 0;
    root_tags(
        &buf,
        &[
            TagCode::ShowFrame,
            TagCode::FrameLabel,
            TagCode::DefineSceneAndFrameLabelData,
            TagCode::SymbolClass,
        ],
        |tag| match tag {
            Tag::ShowFrame => {
                frame += 1;
                Ok(())
            }
            Tag::FrameLabel(label) => add_cell(frame, label.label),
            Tag::DefineSceneAndFrameLabelData(data) => data
                .frame_labels
                .into_iter()
                .try_for_each(|label| add_cell(label.frame_num, label.label)),
            Tag::SymbolClass(links) => {
                for link in links {
                    let class = link.class_name.to_str_lossy(encoding);
                    if link.id == 0 {
                        document = Some(class.into_owned());
                    } else if let Some((_, n)) = class.rsplit_once("Pad_")
                        && !n.is_empty()
                        && n.bytes().all(|b| b.is_ascii_digit())
                    {
                        pad_symbols.insert(link.id);
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        },
    )?;
    map.cells.sort_by_key(|c| c.frame);
    let mut seen = HashSet::new();
    map.cells.retain(|c| {
        !c.name.is_empty() && c.frame < frame && seen.insert(c.name.to_ascii_lowercase())
    });

    let mut stage: BTreeMap<u16, Instance> = BTreeMap::new();
    frame = 0;
    root_tags(
        &buf,
        &[
            TagCode::ShowFrame,
            TagCode::PlaceObject,
            TagCode::PlaceObject2,
            TagCode::PlaceObject3,
            TagCode::RemoveObject,
            TagCode::RemoveObject2,
            TagCode::DoAbc,
            TagCode::DoAbc2,
        ],
        |tag| match tag {
            Tag::PlaceObject(placement) => {
                let depth = placement.depth;
                let object = match placement.action {
                    PlaceObjectAction::Place(symbol) => {
                        let placed = stage.entry(depth).or_default();
                        *placed = Instance {
                            symbol,
                            ..Instance::default()
                        };
                        placed
                    }
                    PlaceObjectAction::Replace(symbol) => {
                        let placed = stage.entry(depth).or_default();
                        placed.symbol = symbol;
                        placed
                    }
                    PlaceObjectAction::Modify => {
                        let Some(placed) = stage.get_mut(&depth) else {
                            return Ok(());
                        };
                        placed
                    }
                };
                object.name = placement.name.or(object.name);
                if let Some(matrix) = placement.matrix {
                    object.matrix = matrix;
                }
                Ok(())
            }
            Tag::RemoveObject(remove) => {
                stage.remove(&remove.depth);
                Ok(())
            }
            Tag::ShowFrame => {
                if map.cells.binary_search_by_key(&frame, |c| c.frame).is_ok() {
                    for object in stage.values() {
                        if let Some(name) = object.name
                            && !name.is_empty()
                            && pad_symbols.contains(&object.symbol)
                        {
                            consume(&mut budget.pads, 1)?;
                            let name = name.to_str_lossy(encoding);
                            consume(&mut budget.string_bytes, name.len())?;
                            map.pads.push(Pad {
                                frame,
                                name: name.into_owned(),
                                x: object.matrix.tx.to_pixels(),
                                y: object.matrix.ty.to_pixels(),
                            });
                        }
                    }
                }
                frame += 1;
                Ok(())
            }
            tag => {
                if let Some(file) = read_abc(tag) {
                    abc::scan_map(&file, document.as_deref(), &mut map, &mut budget)?;
                }
                Ok(())
            }
        },
    )?;
    let mut items = HashSet::new();
    map.items.retain(|item| items.insert(*item));
    Ok(map)
}
