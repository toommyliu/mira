use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORDS: usize = 65_536;
const MAX_CELLS: usize = 4096;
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
        let Some(pads) = self.cell(cell).map(|cell| &cell.pads) else {
            return pad;
        };
        if pads.is_empty() || pads.iter().any(|p| p.name == pad) {
            return pad;
        }
        pads.iter()
            .find(|p| p.name == "Left")
            .unwrap_or(&pads[0])
            .name
            .as_str()
    }

    pub fn arrival(&self, cell: &str, pad: &str) -> (i32, i32) {
        self.cell(cell)
            .and_then(|cell| cell.pads.iter().find(|p| p.name == pad))
            .map_or(STAGE_CENTER, |pad| (pad.x, pad.y))
    }
}

pub fn read(bytes: &[u8]) -> io::Result<MapFile> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid map file");
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let header = bytes.get(..8).ok_or_else(invalid)?;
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
    timeline(body).ok_or_else(invalid)
}

struct Placed {
    character: u16,
    name: Option<String>,
    x: i32,
    y: i32,
}

struct Labeled {
    frame: usize,
    name: String,
    stage: Vec<(String, u16, i32, i32)>,
}

fn timeline(body: &[u8]) -> Option<MapFile> {
    let bits = body.first()? >> 3;
    let mut r = Reader::at(body, (5 + 4 * bits as usize).div_ceil(8) + 4);
    let mut frame = 0;
    let mut label = None;
    let mut labeled: Vec<Labeled> = Vec::new();
    let mut stage: BTreeMap<u16, Placed> = BTreeMap::new();
    let mut classes: HashMap<u16, String> = HashMap::new();
    let mut setters = Vec::new();
    let mut ended = false;
    for _ in 0..MAX_RECORDS {
        let tag = r.u16()?;
        let mut len = (tag & 63) as usize;
        if len == 63 {
            len = r.u32()? as usize;
        }
        let data = r.bytes(len)?;
        match tag >> 6 {
            0 => {
                ended = true;
                break;
            }
            1 => {
                if let Some(name) = label.take()
                    && !labeled.iter().any(|l| l.name == name)
                {
                    if labeled.len() >= MAX_CELLS {
                        return None;
                    }
                    let stage = stage
                        .values()
                        .filter_map(|p| Some((p.name.clone()?, p.character, p.x, p.y)))
                        .collect();
                    labeled.push(Labeled { frame, name, stage });
                }
                frame += 1;
            }
            43 => {
                let name = Reader::at(data, 0).cstr()?;
                if !name.is_empty() {
                    label = Some(name);
                }
            }
            26 | 70 => place(&mut stage, data, tag >> 6 == 70)?,
            5 => {
                stage.remove(&Reader::at(data, 2).u16()?);
            }
            28 => {
                stage.remove(&Reader::at(data, 0).u16()?);
            }
            76 => {
                let mut r = Reader::at(data, 0);
                for _ in 0..r.u16()? {
                    let id = r.u16()?;
                    classes.insert(id, r.cstr()?);
                }
            }
            72 => setters.extend(abc::setters(data).unwrap_or_default()),
            82 => {
                let mut r = Reader::at(data, 4);
                r.cstr()?;
                setters.extend(abc::setters(&data[r.at..]).unwrap_or_default());
            }
            _ => {}
        }
    }
    if !ended {
        return None;
    }
    let is_pad = |character: &u16| {
        classes
            .get(character)
            .and_then(|class| class.rsplit_once(".Pad_"))
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let document = classes.get(&0);
    let mut cells: Vec<Cell> = labeled
        .iter()
        .map(|l| Cell {
            name: l.name.clone(),
            pads: l
                .stage
                .iter()
                .filter(|(_, character, _, _)| is_pad(character))
                .map(|(name, _, x, y)| Pad {
                    name: name.clone(),
                    x: *x,
                    y: *y,
                })
                .collect(),
            doors: vec![],
        })
        .collect();
    for setter in setters.into_iter().filter(|s| Some(&s.class) == document) {
        let Some(at) = labeled.iter().rposition(|l| l.frame <= setter.frame) else {
            continue;
        };
        cells[at].doors.extend(setter.door());
    }
    Some(MapFile { cells })
}

fn place(stage: &mut BTreeMap<u16, Placed>, data: &[u8], three: bool) -> Option<()> {
    let mut r = Reader::at(data, 0);
    let flags = r.u8()?;
    let flags2 = if three { r.u8()? } else { 0 };
    let depth = r.u16()?;
    if flags2 & 8 != 0 || (flags2 & 16 != 0 && flags & 2 != 0) {
        r.cstr()?;
    }
    let character = if flags & 2 != 0 { Some(r.u16()?) } else { None };
    let position = if flags & 4 != 0 {
        Some(r.translation()?)
    } else {
        None
    };
    if flags & 8 != 0 {
        r.color_transform()?;
    }
    if flags & 16 != 0 {
        r.u16()?;
    }
    let name = if flags & 32 != 0 {
        Some(r.cstr()?)
    } else {
        None
    };
    match stage.get_mut(&depth) {
        Some(placed) if flags & 1 != 0 => {
            placed.character = character.unwrap_or(placed.character);
            (placed.x, placed.y) = position.unwrap_or((placed.x, placed.y));
            placed.name = name.or(placed.name.take());
        }
        _ => {
            if let Some(character) = character {
                let (x, y) = position.unwrap_or_default();
                stage.insert(
                    depth,
                    Placed {
                        character,
                        name,
                        x,
                        y,
                    },
                );
            }
        }
    }
    Some(())
}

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

    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }

    fn u30(&mut self) -> Option<u32> {
        let mut value = 0;
        for shift in (0..35).step_by(7) {
            let byte = self.u8()?;
            value |= u32::from(byte & 127) << shift;
            if byte & 128 == 0 {
                break;
            }
        }
        Some(value)
    }

    fn cstr(&mut self) -> Option<String> {
        let rest = self.data.get(self.at..)?;
        let end = rest.iter().position(|b| *b == 0)?;
        self.at += end + 1;
        String::from_utf8(rest[..end].to_vec()).ok()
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

mod abc {
    use super::{Door, Reader};

    pub(super) struct Setter {
        pub(super) class: String,
        pub(super) frame: usize,
        target: Option<String>,
        cell: Option<String>,
        pad: Option<String>,
        id: Option<i64>,
    }

    impl Setter {
        fn set(&mut self, target: &str, property: &str, value: Option<Value>) {
            self.target = Some(target.to_owned());
            match (property, value) {
                ("tCell", Some(Value::Str(cell))) => self.cell = Some(cell.to_owned()),
                ("tPad", Some(Value::Str(pad))) => self.pad = Some(pad.to_owned()),
                ("tID", Some(Value::Num(id))) if id.fract() == 0.0 => self.id = Some(id as i64),
                ("tID", Some(Value::Str(id))) => self.id = id.parse().ok(),
                _ => {}
            }
        }

        pub(super) fn door(self) -> Option<Door> {
            let id = self
                .id
                .or_else(|| self.target.as_deref()?.strip_prefix("ia")?.parse().ok())?;
            Some(Door {
                id,
                cell: self.cell?,
                pad: self.pad?,
            })
        }
    }

    #[derive(Clone, Copy)]
    enum Value<'a> {
        Str(&'a str),
        Num(f64),
    }

    #[derive(Clone, Default)]
    struct Name {
        space: Option<u32>,
        local: Option<String>,
    }

    struct Pool {
        ints: Vec<f64>,
        uints: Vec<f64>,
        doubles: Vec<f64>,
        strings: Vec<String>,
        spaces: Vec<String>,
        names: Vec<Name>,
    }

    impl Pool {
        fn string(&self, i: u32) -> Option<&str> {
            self.strings.get(i as usize).map(String::as_str)
        }

        fn local(&self, i: u32) -> Option<&str> {
            self.names.get(i as usize)?.local.as_deref()
        }

        fn qualified(&self, i: u32) -> Option<String> {
            let name = self.names.get(i as usize)?;
            let local = name.local.as_deref()?;
            let space = self.spaces.get(name.space? as usize)?;
            Some(if space.is_empty() {
                local.to_owned()
            } else {
                format!("{space}.{local}")
            })
        }
    }

    pub(super) fn setters(data: &[u8]) -> Option<Vec<Setter>> {
        let mut r = Reader::at(data, 4);
        let pool = pool(&mut r)?;
        for _ in 0..r.u30()? {
            let params = r.u30()?;
            r.u30()?;
            for _ in 0..params {
                r.u30()?;
            }
            r.u30()?;
            let flags = r.u8()?;
            if flags & 8 != 0 {
                for _ in 0..r.u30()? {
                    r.u30()?;
                    r.u8()?;
                }
            }
            if flags & 128 != 0 {
                for _ in 0..params {
                    r.u30()?;
                }
            }
        }
        for _ in 0..r.u30()? {
            r.u30()?;
            for _ in 0..r.u30()? {
                r.u30()?;
                r.u30()?;
            }
        }
        let classes = r.u30()?;
        let mut methods = Vec::new();
        for _ in 0..classes {
            let class = pool.qualified(r.u30()?);
            r.u30()?;
            if r.u8()? & 8 != 0 {
                r.u30()?;
            }
            for _ in 0..r.u30()? {
                r.u30()?;
            }
            r.u30()?;
            for (name, method) in traits(&mut r, &pool)? {
                if let Some(class) = &class
                    && name.starts_with("__setProp_")
                {
                    methods.push((class.clone(), name, method));
                }
            }
        }
        for _ in 0..classes {
            r.u30()?;
            traits(&mut r, &pool)?;
        }
        for _ in 0..r.u30()? {
            r.u30()?;
            traits(&mut r, &pool)?;
        }
        let mut bodies = std::collections::HashMap::new();
        for _ in 0..r.u30()? {
            let method = r.u30()?;
            for _ in 0..4 {
                r.u30()?;
            }
            let len = r.u30()? as usize;
            bodies.insert(method, r.bytes(len)?);
            for _ in 0..r.u30()? {
                for _ in 0..5 {
                    r.u30()?;
                }
            }
            traits(&mut r, &pool)?;
        }
        Some(
            methods
                .into_iter()
                .filter_map(|(class, name, method)| {
                    let frame = name.rsplit('_').next()?.parse().ok()?;
                    let mut setter = Setter {
                        class,
                        frame,
                        target: None,
                        cell: None,
                        pad: None,
                        id: None,
                    };
                    assign(&mut setter, bodies.get(&method)?, &pool);
                    Some(setter)
                })
                .collect(),
        )
    }

    fn pool(r: &mut Reader) -> Option<Pool> {
        let mut ints = vec![0.0];
        for _ in 1..r.u30()?.max(1) {
            ints.push(f64::from(r.u30()? as i32));
        }
        let mut uints = vec![0.0];
        for _ in 1..r.u30()?.max(1) {
            uints.push(f64::from(r.u30()?));
        }
        let mut doubles = vec![0.0];
        for _ in 1..r.u30()?.max(1) {
            doubles.push(r.f64()?);
        }
        let mut strings = vec![String::new()];
        for _ in 1..r.u30()?.max(1) {
            let len = r.u30()? as usize;
            strings.push(String::from_utf8_lossy(r.bytes(len)?).into_owned());
        }
        let mut spaces = vec![String::new()];
        for _ in 1..r.u30()?.max(1) {
            r.u8()?;
            spaces.push(strings.get(r.u30()? as usize)?.clone());
        }
        for _ in 1..r.u30()?.max(1) {
            for _ in 0..r.u30()? {
                r.u30()?;
            }
        }
        let mut names = vec![Name::default()];
        for _ in 1..r.u30()?.max(1) {
            let local = |r: &mut Reader| Some(strings.get(r.u30()? as usize)?.clone());
            names.push(match r.u8()? {
                7 | 13 => {
                    let space = r.u30()?;
                    Name {
                        space: Some(space),
                        local: local(r)?.into(),
                    }
                }
                15 | 16 => Name {
                    space: None,
                    local: local(r)?.into(),
                },
                9 | 14 => {
                    let local = local(r)?;
                    r.u30()?;
                    Name {
                        space: None,
                        local: Some(local),
                    }
                }
                27 | 28 => {
                    r.u30()?;
                    Name::default()
                }
                17 | 18 => Name::default(),
                29 => {
                    r.u30()?;
                    for _ in 0..r.u30()? {
                        r.u30()?;
                    }
                    Name::default()
                }
                _ => return None,
            });
        }
        Some(Pool {
            ints,
            uints,
            doubles,
            strings,
            spaces,
            names,
        })
    }

    fn traits(r: &mut Reader, pool: &Pool) -> Option<Vec<(String, u32)>> {
        let mut methods = Vec::new();
        for _ in 0..r.u30()? {
            let name = pool.local(r.u30()?).map(str::to_owned);
            let kind = r.u8()?;
            match kind & 15 {
                0 | 6 => {
                    r.u30()?;
                    r.u30()?;
                    if r.u30()? != 0 {
                        r.u8()?;
                    }
                }
                1..=3 => {
                    r.u30()?;
                    let method = r.u30()?;
                    methods.extend(name.map(|name| (name, method)));
                }
                4 | 5 => {
                    r.u30()?;
                    r.u30()?;
                }
                _ => return None,
            }
            if kind & 0x40 != 0 {
                for _ in 0..r.u30()? {
                    r.u30()?;
                }
            }
        }
        Some(methods)
    }

    const BARE: &[u8] = &[
        0x02, 0x09, 0x1d, 0x29, 0x2a, 0x2b, 0x30, 0x47, 0x48, 0x57, 0x64, 0x73, 0x82, 0x85, 0xd0,
        0xd1, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0x96, 0xab, 0xae, 0xb0,
    ];
    const INDEXED: &[u8] = &[
        0x08, 0x5a, 0x5d, 0x5e, 0x62, 0x63, 0x6c, 0x6d, 0x80, 0xf0, 0xf1,
    ];

    fn assign(setter: &mut Setter, code: &[u8], pool: &Pool) {
        let mut r = Reader::at(code, 0);
        let mut target = None;
        let mut value = None;
        let number = |numbers: &[f64], i: u32| numbers.get(i as usize).copied().map(Value::Num);
        while let Some(op) = r.u8() {
            let step = match op {
                0x60 | 0x66 => r.u30().map(|i| target = pool.local(i)),
                0x2c => r.u30().map(|i| value = pool.string(i).map(Value::Str)),
                0x24 => r.u8().map(|b| value = Some(Value::Num(f64::from(b as i8)))),
                0x25 => r
                    .u30()
                    .map(|v| value = Some(Value::Num(f64::from(v as u16 as i16)))),
                0x2d => r.u30().map(|i| value = number(&pool.ints, i)),
                0x2e => r.u30().map(|i| value = number(&pool.uints, i)),
                0x2f => r.u30().map(|i| value = number(&pool.doubles, i)),
                0x20 | 0x21 | 0x26 | 0x27 | 0x28 => {
                    value = None;
                    Some(())
                }
                0x61 | 0x68 => r.u30().map(|i| {
                    if let (Some(name), Some(on)) = (pool.local(i), target) {
                        setter.set(on, name, value);
                    }
                }),
                op if BARE.contains(&op) => Some(()),
                op if INDEXED.contains(&op) => r.u30().map(drop),
                0x65 => r.u8().map(drop),
                0x46 => r.u30().and(r.u30()).map(drop),
                0x0c..=0x1a => r.bytes(3).map(drop),
                0xef => r.u8().and(r.u30()).and(r.u8()).and(r.u30()).map(drop),
                _ => None,
            };
            if step.is_none() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    struct MapCell<'a> {
        name: &'a str,
        pads: &'a [(&'a str, i32, i32)],
        doors: &'a [(i64, &'a str, &'a str)],
    }

    impl<'a> MapCell<'a> {
        fn named(name: &'a str) -> Self {
            Self {
                name,
                pads: &[],
                doors: &[],
            }
        }
    }

    fn tag(out: &mut Vec<u8>, kind: u16, data: &[u8]) {
        if data.len() < 63 {
            out.extend_from_slice(&((kind << 6) | data.len() as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&((kind << 6) | 63).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        }
        out.extend_from_slice(data);
    }

    fn matrix_xy(x: i32, y: i32) -> Vec<u8> {
        let tx = x * 20;
        let ty = y * 20;
        let bits_for = |v: i32| -> u32 {
            if v == 0 {
                return 0;
            }
            for b in 1..=31 {
                let min = -(1i64 << (b - 1));
                let max = (1i64 << (b - 1)) - 1;
                if (min..=max).contains(&i64::from(v)) {
                    return b;
                }
            }
            31
        };
        let n = bits_for(tx).max(bits_for(ty));
        let mut packed = Vec::new();
        let mut cur = 0u8;
        let mut used = 0u8;
        let mut push = |val: u32, count: u32| {
            for shift in (0..count).rev() {
                cur = (cur << 1) | ((val >> shift) & 1) as u8;
                used += 1;
                if used == 8 {
                    packed.push(cur);
                    cur = 0;
                    used = 0;
                }
            }
        };
        push(0, 1);
        push(0, 1);
        push(n, 5);
        push((tx as u32) & ((1u32 << n).wrapping_sub(1)), n);
        push((ty as u32) & ((1u32 << n).wrapping_sub(1)), n);
        if used > 0 {
            packed.push(cur << (8 - used));
        }
        packed
    }

    fn u30(out: &mut Vec<u8>, mut value: u32) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn abc_doors(cells: &[MapCell<'_>]) -> Vec<u8> {
        let mut strings: Vec<String> = vec![String::new()];
        let mut str_id = |s: &str| -> u32 {
            if let Some(i) = strings.iter().position(|e| e == s) {
                return i as u32;
            }
            strings.push(s.to_owned());
            (strings.len() - 1) as u32
        };
        let mut names: Vec<(u32, u32)> = vec![(0, 0)];
        let mut qname = |ns: u32, name: u32| -> u32 {
            if let Some(i) = names.iter().position(|&e| e == (ns, name)) {
                return i as u32;
            }
            names.push((ns, name));
            (names.len() - 1) as u32
        };
        let ns_pkg = str_id("map_fla");
        let ns_empty = str_id("");
        let doc_local = str_id("MainTimeline");
        let doc_qn = qname(1, doc_local);
        let t_cell = qname(2, str_id("tCell"));
        let t_pad = qname(2, str_id("tPad"));
        let t_id = qname(2, str_id("tID"));

        let mut setters: Vec<(u32, Vec<u8>)> = Vec::new();
        for (frame, cell) in cells.iter().enumerate() {
            for (idx, &(door_id, target_cell, target_pad)) in cell.doors.iter().enumerate() {
                let target_qn = qname(2, str_id(&format!("door_{frame}_{idx}")));
                let method_qn = qname(2, str_id(&format!("__setProp_door_{idx}_f_{frame}")));
                let c_str = str_id(target_cell);
                let p_str = str_id(target_pad);
                let id_str = str_id(&door_id.to_string());
                let mut code = Vec::new();
                code.push(0x60);
                u30(&mut code, target_qn);
                code.push(0x2c);
                u30(&mut code, c_str);
                code.push(0x61);
                u30(&mut code, t_cell);
                code.push(0x2c);
                u30(&mut code, p_str);
                code.push(0x61);
                u30(&mut code, t_pad);
                code.push(0x2c);
                u30(&mut code, id_str);
                code.push(0x61);
                u30(&mut code, t_id);
                setters.push((method_qn, code));
            }
        }
        let mut abc = vec![0x10, 0x00, 0x2e, 0x00];
        u30(&mut abc, 0);
        u30(&mut abc, 0);
        u30(&mut abc, 0);
        u30(&mut abc, strings.len() as u32);
        for s in &strings[1..] {
            u30(&mut abc, s.len() as u32);
            abc.extend_from_slice(s.as_bytes());
        }
        u30(&mut abc, 3);
        abc.push(0x16);
        u30(&mut abc, ns_pkg);
        abc.push(0x16);
        u30(&mut abc, ns_empty);
        u30(&mut abc, 0);
        u30(&mut abc, names.len() as u32);
        for &(ns, local) in &names[1..] {
            abc.push(7);
            u30(&mut abc, ns);
            u30(&mut abc, local);
        }
        u30(&mut abc, setters.len() as u32);
        for _ in &setters {
            u30(&mut abc, 0);
            u30(&mut abc, 0);
            u30(&mut abc, 0);
            abc.push(0);
        }
        u30(&mut abc, 0);
        u30(&mut abc, 1);
        u30(&mut abc, doc_qn);
        u30(&mut abc, 0);
        abc.push(0);
        u30(&mut abc, 0);
        u30(&mut abc, 0);
        u30(&mut abc, setters.len() as u32);
        for (i, (name, _)) in setters.iter().enumerate() {
            u30(&mut abc, *name);
            abc.push(1);
            u30(&mut abc, 0);
            u30(&mut abc, i as u32);
        }
        u30(&mut abc, 0);
        u30(&mut abc, 0);
        u30(&mut abc, 0);
        u30(&mut abc, setters.len() as u32);
        for (i, (_, code)) in setters.iter().enumerate() {
            u30(&mut abc, i as u32);
            for _ in 0..4 {
                u30(&mut abc, 0);
            }
            u30(&mut abc, code.len() as u32);
            abc.extend_from_slice(code);
            u30(&mut abc, 0);
            u30(&mut abc, 0);
        }
        abc
    }

    fn build_swf(cells: &[MapCell<'_>]) -> Vec<u8> {
        let mut body = vec![0, 0, 24, 1, 0];
        let mut symbols = Vec::new();
        symbols.extend_from_slice(&2u16.to_le_bytes());
        symbols.extend_from_slice(&0u16.to_le_bytes());
        symbols.extend_from_slice(b"map_fla.MainTimeline\0");
        symbols.extend_from_slice(&1u16.to_le_bytes());
        symbols.extend_from_slice(b"map_fla.Pad_1\0");
        tag(&mut body, 76, &symbols);

        let mut prev_depths = 0u16;
        for cell in cells {
            for d in 1..=prev_depths {
                tag(&mut body, 28, &d.to_le_bytes());
            }
            prev_depths = cell.pads.len() as u16;
            let mut label = cell.name.as_bytes().to_vec();
            label.push(0);
            tag(&mut body, 43, &label);
            for (i, &(pad, x, y)) in cell.pads.iter().enumerate() {
                let mut data = vec![2 | 4 | 32];
                data.extend_from_slice(&((i + 1) as u16).to_le_bytes());
                data.extend_from_slice(&1u16.to_le_bytes());
                data.extend_from_slice(&matrix_xy(x, y));
                data.extend_from_slice(pad.as_bytes());
                data.push(0);
                tag(&mut body, 26, &data);
            }
            tag(&mut body, 1, &[]);
        }
        let mut do_abc = vec![1, 0, 0, 0, 0];
        do_abc.extend_from_slice(&abc_doors(cells));
        tag(&mut body, 82, &do_abc);
        tag(&mut body, 0, &[]);

        let mut swf = Vec::with_capacity(8 + body.len());
        swf.extend_from_slice(b"FWS\x0a");
        swf.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
        swf.extend_from_slice(&body);
        swf
    }

    #[test]
    fn map_cells_come_from_frame_labels() {
        let cells = [
            MapCell::named("Enter"),
            MapCell::named("Side1"),
            MapCell::named("Blank"),
            MapCell::named("Enter"),
        ];
        let bytes = build_swf(&cells);
        let names = |map: MapFile| map.cells.into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(names(read(&bytes).unwrap()), ["Enter", "Side1", "Blank"]);
        let mut encoded =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoded.write_all(&bytes[8..]).unwrap();
        let compressed = [b"CWS\x0a\0\0\0\0".as_slice(), &encoded.finish().unwrap()].concat();
        assert_eq!(
            names(read(&compressed).unwrap()),
            ["Enter", "Side1", "Blank"]
        );
        assert!(read(b"FWS").is_err());
        assert!(read(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn map_cells_list_their_pads_and_doors() {
        let bytes = build_swf(&[
            MapCell {
                name: "Enter",
                pads: &[("Spawn", 322, 350), ("Right", 788, 350)],
                doors: &[(5, "r2", "Left"), (6, "r3", "Top")],
            },
            MapCell {
                name: "r2",
                pads: &[("Left", 190, 350)],
                doors: &[(7, "Enter", "Right")],
            },
            MapCell::named("Blank"),
        ]);
        let map = read(&bytes).unwrap();
        let pad = |name: &str, x, y| Pad {
            name: name.into(),
            x,
            y,
        };
        let door = |id, cell: &str, pad: &str| Door {
            id,
            cell: cell.into(),
            pad: pad.into(),
        };
        assert_eq!(
            map.cells,
            [
                Cell {
                    name: "Enter".into(),
                    pads: vec![pad("Spawn", 322, 350), pad("Right", 788, 350)],
                    doors: vec![door(5, "r2", "Left"), door(6, "r3", "Top")],
                },
                Cell {
                    name: "r2".into(),
                    pads: vec![pad("Left", 190, 350)],
                    doors: vec![door(7, "Enter", "Right")],
                },
                Cell {
                    name: "Blank".into(),
                    pads: vec![],
                    doors: vec![],
                },
            ]
        );
        assert_eq!(map.arrival("enter", "Spawn"), (322, 350));
        assert_eq!(map.pad_in("r2", "Missing"), "Left");
    }
}
