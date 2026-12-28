use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read};

use swf::avm2::types::{AbcFile, Index, Multiname, Namespace, Op, TraitKind};
use swf::extensions::ReadSwfExt;
use swf::{PlaceObjectAction, TagCode};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORDS: usize = 65_536;
const MAX_CELLS: usize = 4096;
const MAX_PADS_TOTAL: usize = 16_384;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_ABC_BYTES: usize = 4 * 1024 * 1024;
const MAX_SETTERS: usize = 4096;
const MAX_SETTER_OPS: usize = 512;
const STAGE_CENTER: (i32, i32) = (480, 275);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MapFile {
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub name: String,
    pub pads: Vec<Pad>,
    pub doors: Vec<Door>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pad {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Door {
    pub id: i64,
    pub cell: String,
    pub pad: String,
}

impl MapFile {
    pub fn cell(&self, name: &str) -> Option<&Cell> {
        self.cells
            .iter()
            .find(|cell| cell.name == name)
            .or_else(|| {
                self.cells
                    .iter()
                    .find(|cell| cell.name.eq_ignore_ascii_case(name))
            })
    }

    pub fn pad_in<'a>(&'a self, cell: &str, pad: &'a str) -> &'a str {
        if pad.eq_ignore_ascii_case("none") {
            return pad;
        }
        let Some(pads) = self.cell(cell).map(|cell| &cell.pads) else {
            return pad;
        };
        if pads.is_empty() {
            return pad;
        }
        if let Some(exact) = pads.iter().find(|p| p.name == pad) {
            return exact.name.as_str();
        }
        if let Some(ci) = pads.iter().find(|p| p.name.eq_ignore_ascii_case(pad)) {
            return ci.name.as_str();
        }
        pads.iter()
            .find(|p| p.name == "Left")
            .unwrap_or(&pads[0])
            .name
            .as_str()
    }

    pub fn arrival(&self, cell: &str, pad: &str) -> (i32, i32) {
        self.cell(cell)
            .and_then(|cell| {
                cell.pads
                    .iter()
                    .find(|p| p.name == pad)
                    .or_else(|| cell.pads.iter().find(|p| p.name.eq_ignore_ascii_case(pad)))
            })
            .map_or(STAGE_CENTER, |pad| (pad.x, pad.y))
    }
}

pub fn read(bytes: &[u8]) -> io::Result<MapFile> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid map file");
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let header = bytes.get(..8).ok_or_else(invalid)?;
    let version = header[3];
    if version == 0 {
        return Err(invalid());
    }
    let mut decompressed = Vec::new();
    let body = match &header[..3] {
        b"FWS" => &bytes[8..],
        b"CWS" => {
            flate2::read::ZlibDecoder::new(&bytes[8..])
                .take(MAX_BYTES + 1)
                .read_to_end(&mut decompressed)?;
            if decompressed.len() as u64 > MAX_BYTES {
                return Err(invalid());
            }
            &decompressed[..]
        }
        _ => return Err(invalid()),
    };
    parse_body(body, version).ok_or_else(invalid)
}

fn take_budget(used: &mut usize, bytes: usize) -> Option<()> {
    *used = used.checked_add(bytes).filter(|&n| n <= MAX_TEXT_BYTES)?;
    Some(())
}

struct PlacedPad<'a> {
    name: Option<Cow<'a, str>>,
    x: i32,
    y: i32,
}

fn is_pad_class(class: &str) -> bool {
    class
        .rsplit_once(".Pad_")
        .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn scan_tags(body: &[u8], version: u8) -> Option<(&[u8], usize)> {
    let mut reader = swf::read::Reader::new(body, version);
    reader.read_rectangle().ok()?;
    reader.read_u16().ok()?;
    reader.read_u16().ok()?;
    let tags = *reader.get_mut();
    Some((tags, tags.len()))
}

fn next_tag<'a>(tags: &mut &'a [u8], version: u8) -> Option<(u16, &'a [u8])> {
    let mut reader = swf::read::Reader::new(tags, version);
    let (code, len) = reader.read_tag_code_and_length().ok()?;
    let rest = *reader.get_mut();
    let (data, tail) = rest.split_at_checked(len)?;
    *tags = tail;
    Some((code, data))
}

fn parse_body(body: &[u8], version: u8) -> Option<MapFile> {
    let (tags_start, _) = scan_tags(body, version)?;

    let mut document: Option<String> = None;
    let mut pad_ids: HashSet<u16> = HashSet::new();
    let mut scene_labels: HashMap<usize, String> = HashMap::new();
    let mut abc_blobs: Vec<&[u8]> = Vec::new();
    let mut abc_bytes = 0usize;

    let mut cursor = tags_start;
    let mut ended = false;
    for _ in 0..MAX_RECORDS {
        let (code, data) = next_tag(&mut cursor, version)?;
        match TagCode::from_u16(code) {
            Some(TagCode::End) => {
                ended = true;
                break;
            }
            Some(TagCode::SymbolClass) => {
                let mut r = swf::read::Reader::new(data, version);
                let encoding = r.encoding();
                let count = r.read_u16().ok()?;
                for _ in 0..count {
                    let id = r.read_u16().ok()?;
                    let name = r.read_str().ok()?.to_str_lossy(encoding);
                    if id == 0 {
                        document = Some(name.into_owned());
                    } else if is_pad_class(&name) {
                        pad_ids.insert(id);
                    }
                }
            }
            Some(TagCode::DefineSceneAndFrameLabelData) => {
                let mut r = swf::read::Reader::new(data, version);
                let encoding = r.encoding();
                if let Ok(scene_data) = r.read_define_scene_and_frame_label_data() {
                    for label in scene_data.frame_labels {
                        if scene_labels.len() >= MAX_CELLS {
                            break;
                        }
                        let name = label.label.to_str_lossy(encoding);
                        if !name.is_empty() {
                            scene_labels
                                .entry(label.frame_num as usize)
                                .or_insert_with(|| name.into_owned());
                        }
                    }
                }
            }
            Some(TagCode::DoAbc) => {
                if let Some(next) = abc_bytes.checked_add(data.len())
                    && next <= MAX_ABC_BYTES
                {
                    abc_bytes = next;
                    abc_blobs.push(data);
                }
            }
            Some(TagCode::DoAbc2) => {
                let mut r = swf::read::Reader::new(data, version);
                if let Ok(abc2) = r.read_do_abc_2()
                    && let Some(next) = abc_bytes.checked_add(abc2.data.len())
                    && next <= MAX_ABC_BYTES
                {
                    abc_bytes = next;
                    abc_blobs.push(abc2.data);
                }
            }
            _ => {}
        }
    }
    if !ended {
        return None;
    }

    let mut stage: BTreeMap<u16, PlacedPad<'_>> = BTreeMap::new();
    let mut cells: Vec<Cell> = Vec::new();
    let mut cell_frames: Vec<usize> = Vec::new();
    let mut seen_cells: HashSet<String> = HashSet::new();
    let mut frame = 0usize;
    let mut label: Option<String> = None;
    let mut total_pads = 0usize;
    let mut text_bytes = 0usize;

    let mut cursor = tags_start;
    for _ in 0..MAX_RECORDS {
        let (code, data) = next_tag(&mut cursor, version)?;
        match TagCode::from_u16(code) {
            Some(TagCode::End) => break,
            Some(TagCode::ShowFrame) => {
                let frame_label = label.take().or_else(|| scene_labels.remove(&frame));
                if let Some(name) = frame_label
                    && seen_cells.insert(name.clone())
                {
                    if cells.len() >= MAX_CELLS {
                        return None;
                    }
                    take_budget(&mut text_bytes, name.len())?;
                    let mut pads = Vec::new();
                    for placed in stage.values() {
                        let Some(pad_name) = &placed.name else {
                            continue;
                        };
                        total_pads = total_pads.checked_add(1).filter(|&n| n <= MAX_PADS_TOTAL)?;
                        take_budget(&mut text_bytes, pad_name.len())?;
                        pads.push(Pad {
                            name: pad_name.as_ref().to_owned(),
                            x: placed.x,
                            y: placed.y,
                        });
                    }
                    cells.push(Cell {
                        name,
                        pads,
                        doors: Vec::new(),
                    });
                    cell_frames.push(frame);
                }
                frame += 1;
            }
            Some(TagCode::FrameLabel) => {
                let mut r = swf::read::Reader::new(data, version);
                let encoding = r.encoding();
                let fl = r.read_frame_label().ok()?;
                let name = fl.label.to_str_lossy(encoding);
                if !name.is_empty() {
                    label = Some(name.into_owned());
                }
            }
            Some(TagCode::PlaceObject) => {
                let mut r = swf::read::Reader::new(data, version);
                let po = r.read_place_object().ok()?;
                apply_place(&mut stage, po, &pad_ids, r.encoding());
            }
            Some(TagCode::PlaceObject2) => {
                let mut r = swf::read::Reader::new(data, version);
                let po = r.read_place_object_2_or_3(2).ok()?;
                apply_place(&mut stage, po, &pad_ids, r.encoding());
            }
            Some(TagCode::PlaceObject3) => {
                let mut r = swf::read::Reader::new(data, version);
                let po = r.read_place_object_2_or_3(3).ok()?;
                apply_place(&mut stage, po, &pad_ids, r.encoding());
            }
            Some(TagCode::RemoveObject) => {
                let mut r = swf::read::Reader::new(data, version);
                let ro = r.read_remove_object_1().ok()?;
                stage.remove(&ro.depth);
            }
            Some(TagCode::RemoveObject2) => {
                let mut r = swf::read::Reader::new(data, version);
                let ro = r.read_remove_object_2().ok()?;
                stage.remove(&ro.depth);
            }
            _ => {}
        }
    }

    if let Some(doc_class) = &document {
        let mut remaining_setters = MAX_SETTERS;
        for blob in abc_blobs {
            if remaining_setters == 0 {
                break;
            }
            for (setter_frame, door) in
                extract_doors(blob, doc_class, &mut remaining_setters, &mut text_bytes)
            {
                let Some(at) = cell_frames.iter().rposition(|&f| f <= setter_frame) else {
                    continue;
                };
                cells[at].doors.push(door);
            }
        }
    }

    Some(MapFile { cells })
}

fn apply_place<'a>(
    stage: &mut BTreeMap<u16, PlacedPad<'a>>,
    po: swf::PlaceObject<'a>,
    pad_ids: &HashSet<u16>,
    encoding: &'static swf::Encoding,
) {
    let pos = po.matrix.map(|m| (m.tx.get() / 20, m.ty.get() / 20));
    let name = po.name.map(|n| n.to_str_lossy(encoding));
    match po.action {
        PlaceObjectAction::Place(id) => {
            if pad_ids.contains(&id) {
                let (x, y) = pos.unwrap_or_default();
                stage.insert(po.depth, PlacedPad { name, x, y });
            } else {
                stage.remove(&po.depth);
            }
        }
        PlaceObjectAction::Replace(id) => {
            if pad_ids.contains(&id) {
                let existing = stage.get(&po.depth);
                let (x, y) = pos.unwrap_or_else(|| existing.map_or((0, 0), |p| (p.x, p.y)));
                let name = name.or_else(|| existing.and_then(|p| p.name.clone()));
                stage.insert(po.depth, PlacedPad { name, x, y });
            } else {
                stage.remove(&po.depth);
            }
        }
        PlaceObjectAction::Modify => {
            if let Some(placed) = stage.get_mut(&po.depth) {
                if let Some((x, y)) = pos {
                    (placed.x, placed.y) = (x, y);
                }
                if name.is_some() {
                    placed.name = name;
                }
            }
        }
    }
}

fn extract_doors(
    abc_bytes: &[u8],
    document: &str,
    remaining_setters: &mut usize,
    text_bytes: &mut usize,
) -> Vec<(usize, Door)> {
    let Ok(abc) = swf::avm2::read::Reader::new(abc_bytes).read() else {
        return Vec::new();
    };
    let mut doors = Vec::new();
    for instance in &abc.instances {
        let Some(class_name) = qualified_name(&abc, instance.name) else {
            continue;
        };
        if class_name != document {
            continue;
        }
        for trait_entry in &instance.traits {
            let method_idx = match trait_entry.kind {
                TraitKind::Method { method, .. }
                | TraitKind::Getter { method, .. }
                | TraitKind::Setter { method, .. }
                | TraitKind::Function {
                    function: method, ..
                } => method,
                _ => continue,
            };
            let Some(name) = local_name(&abc, trait_entry.name) else {
                continue;
            };
            if !name.starts_with("__setProp_") {
                continue;
            }
            if *remaining_setters == 0 {
                return doors;
            }
            *remaining_setters -= 1;
            let Some(frame) = name
                .rsplit('_')
                .next()
                .and_then(|n| n.parse::<usize>().ok())
            else {
                continue;
            };
            let Some(body) = abc
                .methods
                .get(method_idx.0 as usize)
                .and_then(|m| m.body)
                .and_then(|b| abc.method_bodies.get(b.0 as usize))
            else {
                continue;
            };
            if let Some(door) = eval_door_setter(&abc, &body.code, text_bytes) {
                doors.push((frame, door));
            }
        }
    }
    doors
}

fn pool_string(abc: &AbcFile, index: Index<String>) -> Option<&str> {
    if index.0 == 0 {
        return Some("");
    }
    let bytes = abc.constant_pool.strings.get((index.0 - 1) as usize)?;
    std::str::from_utf8(bytes).ok()
}

fn local_name(abc: &AbcFile, index: Index<Multiname>) -> Option<&str> {
    let mn = abc
        .constant_pool
        .multinames
        .get(index.0.checked_sub(1)? as usize)?;
    match *mn {
        Multiname::QName { name, .. }
        | Multiname::QNameA { name, .. }
        | Multiname::RTQName { name }
        | Multiname::RTQNameA { name }
        | Multiname::Multiname { name, .. }
        | Multiname::MultinameA { name, .. } => pool_string(abc, name),
        _ => None,
    }
}

fn qualified_name(abc: &AbcFile, index: Index<Multiname>) -> Option<String> {
    let mn = abc
        .constant_pool
        .multinames
        .get(index.0.checked_sub(1)? as usize)?;
    let Multiname::QName { namespace, name } = *mn else {
        return None;
    };
    let local = pool_string(abc, name)?;
    let ns_str = if namespace.0 == 0 {
        ""
    } else {
        let ns = abc
            .constant_pool
            .namespaces
            .get((namespace.0 - 1) as usize)?;
        match *ns {
            Namespace::Namespace(s)
            | Namespace::Package(s)
            | Namespace::PackageInternal(s)
            | Namespace::Protected(s)
            | Namespace::Explicit(s)
            | Namespace::StaticProtected(s)
            | Namespace::Private(s) => pool_string(abc, s)?,
        }
    };
    Some(if ns_str.is_empty() {
        local.to_owned()
    } else {
        format!("{ns_str}.{local}")
    })
}

#[derive(Clone, Copy)]
enum StackVal<'a> {
    Local(u32),
    Obj(&'a str),
    Str(&'a str),
    Num(f64),
    Other,
}

fn eval_door_setter(abc: &AbcFile, code: &[u8], text_bytes: &mut usize) -> Option<Door> {
    let mut reader = swf::avm2::read::Reader::new(code);
    let mut stack: Vec<StackVal<'_>> = Vec::new();
    let mut target: Option<&str> = None;
    let mut cell: Option<&str> = None;
    let mut pad: Option<&str> = None;
    let mut id: Option<i64> = None;
    let mut ops = 0usize;

    while !reader.as_slice().is_empty() {
        ops += 1;
        if ops > MAX_SETTER_OPS {
            return None;
        }
        let op = reader.read_op().ok()?;
        match op {
            Op::GetLocal { index } => stack.push(StackVal::Local(index)),
            Op::PushScope | Op::PushWith | Op::Pop | Op::SetLocal { .. } => {
                stack.pop();
            }
            Op::SetSlot { .. } => {
                stack.pop();
                stack.pop();
            }
            Op::PopScope
            | Op::Nop
            | Op::Debug { .. }
            | Op::DebugFile { .. }
            | Op::DebugLine { .. }
            | Op::Kill { .. }
            | Op::CoerceA
            | Op::CoerceS
            | Op::Coerce { .. } => {}
            Op::Dup => {
                let top = stack.last().copied().unwrap_or(StackVal::Other);
                stack.push(top);
            }
            Op::Swap => {
                let len = stack.len();
                if len >= 2 {
                    stack.swap(len - 1, len - 2);
                }
            }
            Op::Label => {
                stack.clear();
            }
            Op::Jump { offset } => {
                let skip = usize::try_from(offset).ok()?;
                let rest = reader
                    .as_slice()
                    .get(skip..)
                    .filter(|rest| !rest.is_empty())?;
                reader = swf::avm2::read::Reader::new(rest);
                stack.clear();
            }
            Op::NewCatch { .. } => stack.push(StackVal::Other),
            Op::GetLex { index } => {
                stack.push(local_name(abc, index).map_or(StackVal::Other, StackVal::Obj));
            }
            Op::FindPropStrict { .. } | Op::FindProperty { .. } => stack.push(StackVal::Other),
            Op::GetProperty { index } => {
                let base = stack.pop();
                let next = match (base, local_name(abc, index)) {
                    (Some(StackVal::Local(0)), Some(name)) => StackVal::Obj(name),
                    _ => StackVal::Other,
                };
                stack.push(next);
            }
            Op::PushString { value } => {
                stack.push(pool_string(abc, value).map_or(StackVal::Other, StackVal::Str));
            }
            Op::PushByte { value } => stack.push(StackVal::Num(f64::from(value as i8))),
            Op::PushShort { value } => stack.push(StackVal::Num(f64::from(value))),
            Op::PushInt { value } => {
                let n = value
                    .0
                    .checked_sub(1)
                    .and_then(|i| abc.constant_pool.ints.get(i as usize))
                    .copied()
                    .unwrap_or(0);
                stack.push(StackVal::Num(f64::from(n)));
            }
            Op::PushUint { value } => {
                let n = value
                    .0
                    .checked_sub(1)
                    .and_then(|i| abc.constant_pool.uints.get(i as usize))
                    .copied()
                    .unwrap_or(0);
                stack.push(StackVal::Num(f64::from(n)));
            }
            Op::PushDouble { value } => {
                let n = value
                    .0
                    .checked_sub(1)
                    .and_then(|i| abc.constant_pool.doubles.get(i as usize))
                    .copied()
                    .unwrap_or(f64::NAN);
                stack.push(StackVal::Num(n));
            }
            Op::PushNull | Op::PushUndefined | Op::PushTrue | Op::PushFalse => {
                stack.push(StackVal::Other);
            }
            Op::SetProperty { index } | Op::InitProperty { index } => {
                let val = stack.pop()?;
                let obj = stack.pop()?;
                let Some(prop) = local_name(abc, index) else {
                    continue;
                };
                if !matches!(prop, "tCell" | "tPad" | "tID") {
                    continue;
                }
                let StackVal::Obj(on) = obj else {
                    return None;
                };
                if let Some(prev) = target
                    && prev != on
                {
                    return None;
                }
                target = Some(on);
                match (prop, val) {
                    ("tCell", StackVal::Str(s)) => cell = Some(s),
                    ("tPad", StackVal::Str(s)) => pad = Some(s),
                    ("tID", StackVal::Num(n)) if n.is_finite() && n.fract() == 0.0 => {
                        id = Some(n as i64);
                    }
                    ("tID", StackVal::Str(s)) => id = s.parse().ok(),
                    _ => return None,
                }
            }
            Op::ReturnVoid => break,
            _ => return None,
        }
    }

    let id = id.or_else(|| target?.strip_prefix("ia")?.parse().ok())?;
    let (cell, pad) = (cell?, pad?);
    take_budget(text_bytes, cell.len().checked_add(pad.len())?)?;
    Some(Door {
        id,
        cell: cell.to_owned(),
        pad: pad.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use swf::avm2::types::{
        AbcFile, Class, ConstantPool, Instance, Method, MethodBody, MethodFlags, Multiname,
        Namespace, Op, Script, Trait, TraitKind,
    };
    use swf::{
        Compression, DefineSceneAndFrameLabelData, DoAbc2, DoAbc2Flag, FrameLabel, FrameLabelData,
        Header, Matrix, PlaceObject, PlaceObjectAction, Rectangle, SwfStr, SymbolClassLink, Tag,
        Twips,
    };

    use super::*;

    fn swf_bytes(tags: &[Tag<'_>], compression: Compression) -> Vec<u8> {
        let header = Header {
            compression,
            version: 10,
            stage_size: Rectangle::default(),
            frame_rate: swf::Fixed8::from_f32(24.0),
            num_frames: 1,
        };
        let mut out = Vec::new();
        swf::write_swf(&header, tags, &mut out).unwrap();
        out
    }

    fn door_abc(class_ns: &str, class_name: &str, methods: Vec<(&str, Vec<Op>)>) -> Vec<u8> {
        let mut strings: Vec<Vec<u8>> = Vec::new();
        let mut add_str = |s: &str| -> Index<String> {
            if let Some(pos) = strings.iter().position(|existing| existing == s.as_bytes()) {
                return Index::new((pos + 1) as u32);
            }
            strings.push(s.as_bytes().to_vec());
            Index::new(strings.len() as u32)
        };
        let empty_s = add_str("");
        let ns_s = add_str(class_ns);
        let cls_s = add_str(class_name);
        let obj_s = add_str("Object");
        let t_cell_s = add_str("tCell");
        let t_pad_s = add_str("tPad");
        let t_id_s = add_str("tID");
        let ia5_s = add_str("ia5");
        let ia6_s = add_str("ia6");
        let r2_s = add_str("r2");
        let left_s = add_str("Left");
        let comp_s = add_str("componentInspectorSetting");

        let mut method_names = Vec::new();
        for (name, _) in &methods {
            method_names.push(add_str(name));
        }

        let namespaces = vec![Namespace::Package(empty_s), Namespace::Package(ns_s)];
        let pkg_empty = Index::new(1);
        let pkg_ns = Index::new(2);

        let mut multinames = vec![
            Multiname::QName {
                namespace: pkg_ns,
                name: cls_s,
            }, // 1
            Multiname::QName {
                namespace: pkg_empty,
                name: obj_s,
            }, // 2
            Multiname::QName {
                namespace: pkg_empty,
                name: t_cell_s,
            }, // 3
            Multiname::QName {
                namespace: pkg_empty,
                name: t_pad_s,
            }, // 4
            Multiname::QName {
                namespace: pkg_empty,
                name: t_id_s,
            }, // 5
            Multiname::QName {
                namespace: pkg_empty,
                name: ia5_s,
            }, // 6
            Multiname::QName {
                namespace: pkg_empty,
                name: ia6_s,
            }, // 7
            Multiname::QName {
                namespace: pkg_empty,
                name: comp_s,
            }, // 8
        ];

        let mut abc_methods = vec![Method {
            params: vec![],
            return_type: Index::new(0),
            name: empty_s,
            flags: MethodFlags::empty(),
            body: None,
        }];
        let mut traits = Vec::new();
        let mut method_bodies = Vec::new();
        let _ = (r2_s, left_s);

        for ((_, ops), name_idx) in methods.into_iter().zip(method_names) {
            multinames.push(Multiname::QName {
                namespace: pkg_empty,
                name: name_idx,
            });
            let mn_idx = Index::new(multinames.len() as u32);
            let method_idx = Index::new(abc_methods.len() as u32);
            let mut code = Vec::new();
            let mut writer = swf::avm2::write::Writer::new(&mut code);
            for op in &ops {
                writer.write_op(op).unwrap();
            }
            let body_idx = Index::new(method_bodies.len() as u32);
            abc_methods.push(Method {
                params: vec![],
                return_type: Index::new(0),
                name: name_idx,
                flags: MethodFlags::empty(),
                body: Some(body_idx),
            });
            method_bodies.push(MethodBody {
                method: method_idx,
                max_stack: 4,
                num_locals: 2,
                init_scope_depth: 0,
                max_scope_depth: 2,
                code,
                exceptions: vec![],
                traits: vec![],
            });
            traits.push(Trait {
                name: mn_idx,
                kind: TraitKind::Method {
                    disp_id: 0,
                    method: method_idx,
                },
                metadata: vec![],
                is_final: false,
                is_override: false,
            });
        }

        let abc = AbcFile {
            major_version: 46,
            minor_version: 16,
            constant_pool: ConstantPool {
                ints: vec![],
                uints: vec![],
                doubles: vec![],
                strings,
                namespaces,
                namespace_sets: vec![],
                multinames,
            },
            methods: abc_methods,
            metadata: vec![],
            instances: vec![Instance {
                name: Index::new(1),
                super_name: Index::new(2),
                is_sealed: false,
                is_final: false,
                is_interface: false,
                protected_namespace: None,
                interfaces: vec![],
                init_method: Index::new(0),
                traits,
            }],
            classes: vec![Class {
                init_method: Index::new(0),
                traits: vec![],
            }],
            scripts: vec![Script {
                init_method: Index::new(0),
                traits: vec![],
            }],
            method_bodies,
        };
        let mut out = Vec::new();
        swf::avm2::write::Writer::new(&mut out).write(abc).unwrap();
        out
    }

    #[test]
    fn reads_frame_labels_scene_labels_pads_and_conservative_doors() {
        // String indices in door_abc: 1="", 2="map_fla", 3="MainTimeline", 4="Object",
        // 5="tCell", 6="tPad", 7="tID", 8="ia5", 9="ia6", 10="r2", 11="Left", 12="componentInspectorSetting"
        // Multiname indices: 3=tCell, 4=tPad, 5=tID, 6=ia5, 7=ia6, 8=componentInspectorSetting
        let valid_setter = vec![
            Op::GetLocal { index: 0 },
            Op::PushScope,
            Op::GetLex {
                index: Index::new(6),
            },
            Op::PushTrue,
            Op::SetProperty {
                index: Index::new(8),
            },
            Op::Jump { offset: 0 },
            Op::GetLex {
                index: Index::new(6),
            },
            Op::PushString {
                value: Index::new(10),
            },
            Op::SetProperty {
                index: Index::new(3),
            },
            Op::GetLex {
                index: Index::new(6),
            },
            Op::PushString {
                value: Index::new(11),
            },
            Op::SetProperty {
                index: Index::new(4),
            },
            Op::GetLex {
                index: Index::new(6),
            },
            Op::PushByte { value: 5 },
            Op::SetProperty {
                index: Index::new(5),
            },
            Op::ReturnVoid,
        ];
        let conflicting_setter = vec![
            Op::GetLex {
                index: Index::new(6),
            },
            Op::PushString {
                value: Index::new(10),
            },
            Op::SetProperty {
                index: Index::new(3),
            },
            Op::GetLex {
                index: Index::new(7),
            },
            Op::PushString {
                value: Index::new(11),
            },
            Op::SetProperty {
                index: Index::new(4),
            },
            Op::ReturnVoid,
        ];
        let mut skipped_body = Vec::new();
        {
            let mut w = swf::avm2::write::Writer::new(&mut skipped_body);
            for op in [
                Op::GetLex {
                    index: Index::new(7),
                },
                Op::PushString {
                    value: Index::new(10),
                },
                Op::SetProperty {
                    index: Index::new(3),
                },
                Op::GetLex {
                    index: Index::new(7),
                },
                Op::PushString {
                    value: Index::new(11),
                },
                Op::SetProperty {
                    index: Index::new(4),
                },
            ] {
                w.write_op(&op).unwrap();
            }
        }
        let jumped_over_setter = vec![
            Op::Jump {
                offset: skipped_body.len() as i32,
            },
            Op::GetLex {
                index: Index::new(7),
            },
            Op::PushString {
                value: Index::new(10),
            },
            Op::SetProperty {
                index: Index::new(3),
            },
            Op::GetLex {
                index: Index::new(7),
            },
            Op::PushString {
                value: Index::new(11),
            },
            Op::SetProperty {
                index: Index::new(4),
            },
            Op::ReturnVoid,
        ];
        let abc = door_abc(
            "map_fla",
            "MainTimeline",
            vec![
                ("__setProp_ia5_Scene1_Layer1_0", valid_setter),
                ("__setProp_ia6_Scene1_Layer1_1", conflicting_setter),
                ("__setProp_ia6_Scene1_Layer1_1", jumped_over_setter),
            ],
        );

        let tags = vec![
            Tag::DefineSceneAndFrameLabelData(DefineSceneAndFrameLabelData {
                scenes: vec![],
                frame_labels: vec![FrameLabelData {
                    frame_num: 1,
                    label: SwfStr::from_utf8_str("r2"),
                }],
            }),
            Tag::FrameLabel(FrameLabel {
                label: SwfStr::from_utf8_str("Enter"),
                is_anchor: false,
            }),
            Tag::PlaceObject(Box::new(PlaceObject {
                version: 2,
                action: PlaceObjectAction::Place(1),
                depth: 1,
                matrix: Some(Matrix::translate(
                    Twips::from_pixels(322.0),
                    Twips::from_pixels(350.0),
                )),
                color_transform: None,
                ratio: None,
                name: Some(SwfStr::from_utf8_str("Spawn")),
                clip_depth: None,
                class_name: None,
                filters: None,
                background_color: None,
                blend_mode: None,
                clip_actions: None,
                has_image: false,
                is_bitmap_cached: None,
                is_visible: None,
                amf_data: None,
            })),
            Tag::ShowFrame,
            Tag::PlaceObject(Box::new(PlaceObject {
                version: 2,
                action: PlaceObjectAction::Replace(1),
                depth: 1,
                matrix: Some(Matrix::translate(
                    Twips::from_pixels(190.0),
                    Twips::from_pixels(350.0),
                )),
                color_transform: None,
                ratio: None,
                name: Some(SwfStr::from_utf8_str("Left")),
                clip_depth: None,
                class_name: None,
                filters: None,
                background_color: None,
                blend_mode: None,
                clip_actions: None,
                has_image: false,
                is_bitmap_cached: None,
                is_visible: None,
                amf_data: None,
            })),
            Tag::ShowFrame,
            Tag::SymbolClass(vec![
                SymbolClassLink {
                    id: 0,
                    class_name: SwfStr::from_utf8_str("map_fla.MainTimeline"),
                },
                SymbolClassLink {
                    id: 1,
                    class_name: SwfStr::from_utf8_str("map_fla.Pad_1"),
                },
            ]),
            Tag::DoAbc2(DoAbc2 {
                flags: DoAbc2Flag::LAZY_INITIALIZE,
                name: SwfStr::from_utf8_str(""),
                data: &abc,
            }),
        ];

        for compression in [Compression::None, Compression::Zlib] {
            let map = read(&swf_bytes(&tags, compression)).unwrap();
            assert_eq!(
                map.cells,
                [
                    Cell {
                        name: "Enter".into(),
                        pads: vec![Pad {
                            name: "Spawn".into(),
                            x: 322,
                            y: 350,
                        }],
                        doors: vec![Door {
                            id: 5,
                            cell: "r2".into(),
                            pad: "Left".into(),
                        }],
                    },
                    Cell {
                        name: "r2".into(),
                        pads: vec![Pad {
                            name: "Left".into(),
                            x: 190,
                            y: 350,
                        }],
                        doors: vec![],
                    },
                ]
            );
            assert_eq!(map.arrival("enter", "spawn"), (322, 350));
            assert_eq!(map.pad_in("r2", "left"), "Left");
            assert_eq!(map.pad_in("r2", "None"), "None");
            assert_eq!(map.pad_in("r2", "Missing"), "Left");
        }
    }

    #[test]
    fn rejects_non_pad_and_oversized_repeated_pad_amplification() {
        let huge = "P".repeat(64 * 1024);
        let huge_str = SwfStr::from_utf8_str(&huge);
        let frame_names: Vec<String> = (0..40).map(|i| format!("c{i}")).collect();
        let mut tags = vec![
            Tag::SymbolClass(vec![SymbolClassLink {
                id: 1,
                class_name: SwfStr::from_utf8_str("map_fla.Pad_1"),
            }]),
            Tag::PlaceObject(Box::new(PlaceObject {
                version: 2,
                action: PlaceObjectAction::Place(1),
                depth: 1,
                matrix: None,
                color_transform: None,
                ratio: None,
                name: Some(huge_str),
                clip_depth: None,
                class_name: None,
                filters: None,
                background_color: None,
                blend_mode: None,
                clip_actions: None,
                has_image: false,
                is_bitmap_cached: None,
                is_visible: None,
                amf_data: None,
            })),
        ];
        for name in &frame_names {
            tags.push(Tag::FrameLabel(FrameLabel {
                label: SwfStr::from_utf8_str(name),
                is_anchor: false,
            }));
            tags.push(Tag::ShowFrame);
        }
        assert!(read(&swf_bytes(&tags, Compression::None)).is_err());

        // Non-pad placements with huge names are ignored completely.
        tags[0] = Tag::SymbolClass(vec![SymbolClassLink {
            id: 2,
            class_name: SwfStr::from_utf8_str("map_fla.Pad_1"),
        }]);
        let map = read(&swf_bytes(&tags, Compression::None)).unwrap();
        assert_eq!(map.cells.len(), 40);
        assert!(map.cells.iter().all(|c| c.pads.is_empty()));

        // Corrupted/truncated inputs fail cleanly.
        assert!(read(b"FWS").is_err());
        let mut corrupt = Vec::new();
        corrupt
            .write_all(b"CWS\x0a\x20\x00\x00\x00not-zlib")
            .unwrap();
        assert!(read(&corrupt).is_err());
    }
}
