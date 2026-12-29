use std::collections::{BTreeMap, HashMap};

use swf::avm2::read::Reader;
use swf::avm2::types::{
    AbcFile, ConstantPool, DefaultValue, Index, Multiname, Op, Trait, TraitKind,
};

use super::{Door, MapBudget, MapFile, MapItem, SwfError, consume};
use crate::{MapItemId, QuestId, flex};

fn entry<T>(values: &[T], index: u32) -> Option<&T> {
    values.get(index.checked_sub(1)? as usize)
}

fn string(pool: &ConstantPool, index: Index<String>) -> Option<&str> {
    str::from_utf8(entry(&pool.strings, index.0)?).ok()
}

fn name(pool: &ConstantPool, index: Index<Multiname>) -> Option<&str> {
    match entry(&pool.multinames, index.0)? {
        Multiname::QName { name, .. }
        | Multiname::QNameA { name, .. }
        | Multiname::Multiname { name, .. }
        | Multiname::MultinameA { name, .. }
        | Multiname::RTQName { name }
        | Multiname::RTQNameA { name } => string(pool, *name),
        _ => None,
    }
}

fn traits<'a>(file: &'a AbcFile, document: Option<&'a str>) -> impl Iterator<Item = &'a Trait> {
    let root = document.and_then(|class| class.rsplit('.').next());
    file.instances
        .iter()
        .zip(&file.classes)
        .filter(move |(instance, _)| {
            root.is_none() || name(&file.constant_pool, instance.name) == root
        })
        .flat_map(|(instance, class)| instance.traits.iter().chain(&class.traits))
        .chain(file.scripts.iter().flat_map(|s| &s.traits))
}

fn is_version(value: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    value
        .split_once('.')
        .is_some_and(|(major, minor)| digits(major) && digits(minor))
}

pub(super) fn version(file: &AbcFile) -> Option<&str> {
    let pool = &file.constant_pool;
    for field in traits(file, None) {
        if let TraitKind::Slot {
            value: Some(DefaultValue::String(index)),
            ..
        }
        | TraitKind::Const {
            value: Some(DefaultValue::String(index)),
            ..
        } = field.kind
            && name(pool, field.name) == Some("vParam")
            && let Some(value) = string(pool, index)
            && is_version(value)
        {
            return Some(value);
        }
    }
    for body in &file.method_bodies {
        for op in constants(pool, &body.code) {
            if let Usage::Set(_, "vParam", Constant::Text(value)) = op
                && is_version(value)
            {
                return Some(value);
            }
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Receiver<'a> {
    Named(&'a str),
    Local(u32),
    Unknown,
}

#[derive(Clone, Copy)]
enum Constant<'a> {
    Text(&'a str),
    Int(i64),
}

impl Constant<'_> {
    fn integer(self) -> Option<i64> {
        match self {
            Self::Int(id) => Some(id),
            Self::Text(s) => s.parse().ok(),
        }
    }
}

enum Usage<'a> {
    Set(Receiver<'a>, &'a str, Constant<'a>),
    Call(&'a str, i64),
}

fn constants<'a>(pool: &'a ConstantPool, code: &'a [u8]) -> impl Iterator<Item = Usage<'a>> {
    let mut reader = Reader::new(code);
    let mut target = Receiver::Unknown;
    let mut pushed = None;
    std::iter::from_fn(move || {
        while let Ok(op) = reader.read_op() {
            match op {
                Op::Debug { .. }
                | Op::DebugFile { .. }
                | Op::DebugLine { .. }
                | Op::CoerceS
                | Op::CoerceA
                | Op::ConvertI
                | Op::ConvertU
                | Op::ConvertD => continue,
                Op::SetProperty { index } | Op::InitProperty { index } => {
                    if let (Some((receiver, value)), Some(key)) = (pushed.take(), name(pool, index))
                    {
                        return Some(Usage::Set(receiver, key, value));
                    }
                }
                Op::CallProperty { index, num_args: 1 }
                | Op::CallPropVoid { index, num_args: 1 }
                | Op::CallPropLex { index, num_args: 1 } => {
                    if let (Some((_, value)), Some(key)) = (pushed.take(), name(pool, index))
                        && let Some(id) = value.integer()
                    {
                        return Some(Usage::Call(key, id));
                    }
                }
                _ => {}
            }
            let value = match op {
                Op::PushString { value } => string(pool, value).map(Constant::Text),
                Op::PushByte { value } => Some(Constant::Int(i64::from(value as i8))),
                Op::PushShort { value } => Some(Constant::Int(i64::from(value))),
                Op::PushInt { value } => {
                    entry(&pool.ints, value.0).map(|&n| Constant::Int(n.into()))
                }
                Op::PushUint { value } => {
                    entry(&pool.uints, value.0).map(|&n| Constant::Int(n.into()))
                }
                Op::PushDouble { value } => entry(&pool.doubles, value.0)
                    .and_then(|&n| flex::integral(n))
                    .map(Constant::Int),
                _ => None,
            };
            pushed = value.map(|v| (target, v));
            target = match op {
                Op::GetLex { index } | Op::GetProperty { index } => {
                    name(pool, index).map_or(Receiver::Unknown, Receiver::Named)
                }
                Op::GetLocal { index } => Receiver::Local(index),
                _ => Receiver::Unknown,
            };
        }
        None
    })
}

fn setter(method: &str) -> Option<(&str, u32)> {
    let rest = method.strip_prefix("__setProp_")?;
    let (path, frame) = rest.rsplit_once('_')?;
    Some((path.split('_').next()?, frame.parse().ok()?))
}

#[derive(Default)]
struct Destination<'a> {
    cell: Option<&'a str>,
    pad: Option<&'a str>,
    id: Option<i64>,
}

pub(super) fn scan_map(
    file: &AbcFile,
    document: Option<&str>,
    map: &mut MapFile,
    budget: &mut MapBudget,
) -> Result<(), SwfError> {
    let pool = &file.constant_pool;
    let mut setters = HashMap::new();
    for field in traits(file, document) {
        if let TraitKind::Method { method, .. } = field.kind
            && let Some(info) = name(pool, field.name).and_then(setter)
        {
            setters.insert(method.0, info);
        }
    }
    for body in &file.method_bodies {
        let method = body.method.0;
        let door = setters.get(&method).copied().or_else(|| {
            let info = file.methods.get(method as usize)?;
            setter(string(pool, info.name)?)
        });
        let mut destinations: BTreeMap<Receiver, Destination> = BTreeMap::new();
        let mut buttons = Vec::new();
        let mut guards = Vec::new();
        let mut calls = Vec::new();
        let mut checks = Vec::new();
        for (at, usage) in constants(pool, &body.code).enumerate() {
            match usage {
                Usage::Set(receiver, key, value)
                    if door.is_some() && matches!(key, "tCell" | "tPad" | "tID") =>
                {
                    let dest = destinations.entry(receiver).or_default();
                    match (key, value) {
                        ("tCell", Constant::Text(s)) => dest.cell = Some(s),
                        ("tPad", Constant::Text(s)) => dest.pad = Some(s),
                        ("tID", v) => dest.id = v.integer(),
                        _ => {}
                    }
                }
                Usage::Set(receiver, key, value) => {
                    let Some(n) = value.integer().filter(|&n| n > 0) else {
                        continue;
                    };
                    if key.eq_ignore_ascii_case("mapItem") || key.eq_ignore_ascii_case("itemdrop") {
                        consume(&mut budget.items, 1)?;
                        buttons.push((at, receiver, MapItemId(n)));
                    } else if key.eq_ignore_ascii_case("intQuest")
                        || key.eq_ignore_ascii_case("questnum")
                    {
                        guards.push((at, receiver, QuestId(n)));
                    }
                }
                Usage::Call(key, n) if n > 0 && key.eq_ignore_ascii_case("isQuestInProgress") => {
                    checks.push((at, QuestId(n)))
                }
                Usage::Call(key, n) if n > 0 && key.eq_ignore_ascii_case("getMapItem") => {
                    consume(&mut budget.items, 1)?;
                    calls.push((at, MapItemId(n)))
                }
                _ => {}
            }
        }
        if let Some((target, frame)) = door
            && let Some(source) = map.cells.iter().rev().find(|c| c.frame <= frame)
        {
            for (receiver, dest) in destinations {
                let instance = match receiver {
                    Receiver::Named(name) => name,
                    _ => target,
                };
                if let (Some(cell), Some(pad)) = (dest.cell, dest.pad)
                    && let Some(id) = dest
                        .id
                        .or_else(|| instance.strip_prefix("ia")?.parse().ok())
                {
                    consume(&mut budget.doors, 1)?;
                    consume(
                        &mut budget.string_bytes,
                        instance.len() + cell.len() + pad.len(),
                    )?;
                    map.doors.push(Door {
                        frame: source.frame,
                        id,
                        instance: instance.into(),
                        cell: cell.into(),
                        pad: pad.into(),
                    });
                }
            }
        }
        for (at, receiver, id) in buttons {
            let quest = guards
                .iter()
                .filter(|(_, target, _)| *target == receiver)
                .min_by_key(|(position, _, _)| position.abs_diff(at))
                .map(|(_, _, quest)| *quest);
            map.items.push(MapItem { id, quest });
        }
        for (at, id) in calls {
            let quest = checks
                .partition_point(|(pos, _)| *pos < at)
                .checked_sub(1)
                .and_then(|index| checks.get(index))
                .map(|(_, quest)| *quest);
            map.items.push(MapItem { id, quest });
        }
    }
    Ok(())
}
