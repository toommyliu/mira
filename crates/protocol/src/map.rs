use std::{
    collections::{BTreeMap, HashSet},
    str,
};

use swf::{
    PlaceObjectAction, Tag,
    avm2::{
        read::Reader,
        types::{ConstantPool, Multiname, Op, TraitKind},
    },
};

use crate::{Position, flex};

pub const MAX_MAP: usize = 32 << 20;

#[derive(Debug, Default)]
pub struct MapFile {
    pub cells: Vec<Cell>,
}

#[derive(Debug)]
pub struct Cell {
    pub name: String,
    pub pads: Vec<Pad>,
    pub doors: Vec<Door>,
    frame: usize,
}

#[derive(Debug, Default, Clone)]
pub struct Pad {
    pub name: String,
    pub position: Position,
}

#[derive(Debug)]
pub struct Door {
    pub id: i32,
    pub cell: String,
    pub pad: String,
}

impl MapFile {
    pub fn cell(&self, name: &str) -> Option<&Cell> {
        self.cells.iter().find(|cell| cell.name == name)
    }

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        // Bound both the download and the declared decompression budget.
        if bytes.len() > MAX_MAP
            || u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize > MAX_MAP
        {
            return None;
        }
        let data = swf::decompress_swf(bytes).ok()?;
        let swf = swf::parse_swf(&data).ok()?;
        let mut pads = HashSet::new();
        let mut document = None;
        let mut blocks = vec![];
        for tag in &swf.tags {
            match tag {
                Tag::SymbolClass(links) => {
                    for link in links {
                        let Ok(name) = str::from_utf8(link.class_name.as_bytes()) else {
                            continue;
                        };
                        let Some(name) = name.rsplit('.').next() else {
                            continue;
                        };
                        if link.id == 0 {
                            document = Some(name);
                        }
                        if name.starts_with("Pad_") {
                            pads.insert(link.id);
                        }
                    }
                }
                Tag::DoAbc(abc) => blocks.push(*abc),
                Tag::DoAbc2(abc) => blocks.push(abc.data),
                _ => {}
            }
        }
        let mut map = MapFile::default();
        let mut frame = 0;
        let mut label = None;
        let mut stage = BTreeMap::<u16, Pad>::new();
        for tag in &swf.tags {
            match tag {
                Tag::FrameLabel(l) => label = str::from_utf8(l.label.as_bytes()).ok(),
                Tag::RemoveObject(obj) => {
                    stage.remove(&obj.depth);
                }
                Tag::PlaceObject(obj) => {
                    match obj.action {
                        PlaceObjectAction::Place(id) | PlaceObjectAction::Replace(id) => {
                            if !pads.contains(&id) {
                                stage.remove(&obj.depth);
                                continue;
                            }
                            if matches!(obj.action, PlaceObjectAction::Place(_)) {
                                stage.insert(obj.depth, Pad::default());
                            } else {
                                stage.entry(obj.depth).or_default();
                            }
                        }
                        PlaceObjectAction::Modify => {}
                    }
                    let Some(pad) = stage.get_mut(&obj.depth) else {
                        continue;
                    };
                    if let Some(name) = obj.name {
                        pad.name = String::from_utf8_lossy(name.as_bytes()).into_owned();
                    }
                    if let Some(matrix) = obj.matrix {
                        pad.position = Position {
                            x: matrix.tx.to_pixels(),
                            y: matrix.ty.to_pixels(),
                        };
                    }
                }
                Tag::ShowFrame => {
                    if let Some(name) = label
                        .take()
                        .filter(|s| !s.is_empty() && map.cell(s).is_none())
                    {
                        map.cells.push(Cell {
                            name: name.to_owned(),
                            frame,
                            pads: stage
                                .values()
                                .filter(|p| !p.name.is_empty())
                                .cloned()
                                .collect(),
                            doors: vec![],
                        });
                    }
                    frame += 1;
                }
                _ => {}
            }
        }
        if let Some(document) = document {
            for abc in blocks {
                map.doors(abc, document);
            }
        }
        Some(map)
    }

    fn doors(&mut self, bytes: &[u8], document: &str) {
        let Ok(abc) = Reader::new(bytes).read() else {
            return;
        };
        let pool = &abc.constant_pool;
        for class in &abc.instances {
            if name(pool, class.name.0) != Some(document) {
                continue;
            }
            for member in &class.traits {
                let TraitKind::Method { method, .. } = member.kind else {
                    continue;
                };
                let Some(frame) = name(pool, member.name.0)
                    .and_then(|n| n.strip_prefix("__setProp_"))
                    .and_then(|n| n.rsplit('_').next()?.parse::<usize>().ok())
                else {
                    continue;
                };
                let Some(body) = abc.methods.get(method.0 as usize).and_then(|m| m.body) else {
                    continue;
                };
                if let Some(cell) = self.cells.iter_mut().rev().find(|c| c.frame <= frame)
                    && let Some(door) = door(pool, &abc.method_bodies[body.0 as usize].code)
                {
                    cell.doors.push(door);
                }
            }
        }
    }
}

fn string(pool: &ConstantPool, index: u32) -> Option<&str> {
    str::from_utf8(pool.strings.get(index.checked_sub(1)? as usize)?).ok()
}

fn name(pool: &ConstantPool, index: u32) -> Option<&str> {
    match pool.multinames.get(index.checked_sub(1)? as usize)? {
        Multiname::QName { name, .. } | Multiname::Multiname { name, .. } => string(pool, name.0),
        _ => None,
    }
}

// Timeline setters assign constants to tCell, tPad and tID. No map code runs.
fn door(pool: &ConstantPool, code: &[u8]) -> Option<Door> {
    let mut reader = Reader::new(code);
    let (mut cell, mut pad, mut id) = (None, None, None);
    let mut literal = None;
    while let Ok(op) = reader.read_op() {
        match op {
            Op::SetProperty { index } | Op::InitProperty { index } => {
                let value = literal.take();
                match (name(pool, index.0), value) {
                    (Some("tCell"), Some(Op::PushString { value })) => cell = string(pool, value.0),
                    (Some("tPad"), Some(Op::PushString { value })) => pad = string(pool, value.0),
                    (Some("tID"), Some(value)) => {
                        id = match value {
                            Op::PushByte { value } => Some(i32::from(value as i8)),
                            Op::PushShort { value } => Some(i32::from(value)),
                            Op::PushInt { value } => {
                                pool.ints.get(value.0.checked_sub(1)? as usize).copied()
                            }
                            Op::PushUint { value } => {
                                i32::try_from(*pool.uints.get(value.0.checked_sub(1)? as usize)?)
                                    .ok()
                            }
                            Op::PushDouble { value } => {
                                flex::whole(*pool.doubles.get(value.0.checked_sub(1)? as usize)?)
                            }
                            Op::PushString { value } => string(pool, value.0)?.parse().ok(),
                            _ => None,
                        }
                    }
                    _ => {}
                }
            }
            Op::CoerceA | Op::ConvertI | Op::CoerceS => {}
            op => literal = Some(op),
        }
    }
    Some(Door {
        id: id?,
        cell: cell?.to_owned(),
        pad: pad?.to_owned(),
    })
}
