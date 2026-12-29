use swf::avm2::types::*;
use swf::avm2::write::Writer;
use swf::{Compression, FrameLabel, Header, SwfStr, Tag};

pub fn movie(compression: Compression, tags: &[Tag]) -> Vec<u8> {
    let header = Header {
        compression,
        num_frames: tags.iter().filter(|t| matches!(t, Tag::ShowFrame)).count() as u16,
        ..Header::default_with_swf_version(15)
    };
    let mut bytes = vec![];
    swf::write_swf(&header, tags, &mut bytes).unwrap();
    bytes
}

pub fn abc(names: &[&str]) -> AbcFile {
    AbcFile {
        major_version: 46,
        minor_version: 16,
        constant_pool: ConstantPool {
            ints: vec![70_000],
            uints: vec![],
            doubles: vec![123.0],
            strings: names.iter().map(|s| s.as_bytes().to_vec()).collect(),
            namespaces: vec![Namespace::Package(Index::new(0))],
            namespace_sets: vec![],
            multinames: (1..=names.len() as u32)
                .map(|i| Multiname::QName {
                    namespace: Index::new(1),
                    name: Index::new(i),
                })
                .collect(),
        },
        methods: vec![],
        method_bodies: vec![],
        metadata: vec![],
        scripts: vec![Script {
            init_method: Index::new(0),
            traits: vec![],
        }],
        instances: vec![],
        classes: vec![],
    }
}

pub fn method(file: &mut AbcFile, name: u32, ops: &[Op]) {
    let index = file.methods.len() as u32;
    let mut code = vec![];
    let mut writer = Writer::new(&mut code);
    for op in ops {
        writer.write_op(op).unwrap();
    }
    writer.write_op(&Op::ReturnVoid).unwrap();
    file.methods.push(Method {
        name: Index::new(name),
        params: vec![],
        return_type: Index::new(0),
        flags: MethodFlags::empty(),
        body: None,
    });
    file.method_bodies.push(MethodBody {
        method: Index::new(index),
        max_stack: 4,
        num_locals: 2,
        init_scope_depth: 0,
        max_scope_depth: 1,
        code,
        exceptions: vec![],
        traits: vec![],
    });
}

pub fn bytes(file: AbcFile) -> Vec<u8> {
    let mut bytes = vec![];
    Writer::new(&mut bytes).write(file).unwrap();
    bytes
}

pub fn push(index: u32) -> Op {
    Op::PushString {
        value: Index::new(index),
    }
}

pub fn set(index: u32) -> Op {
    Op::SetProperty {
        index: Index::new(index),
    }
}

pub fn label(name: &str) -> Tag<'_> {
    Tag::FrameLabel(FrameLabel {
        label: SwfStr::from_utf8_str(name),
        is_anchor: false,
    })
}
