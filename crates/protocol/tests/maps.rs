use mira_protocol::{MapFile, Position};
use swf::{
    SwfStr, Tag, Twips,
    avm2::{types::*, write::Writer},
};

fn setters() -> Vec<u8> {
    let mut code = Vec::new();
    for (field, op) in [
        (
            3,
            Op::PushString {
                value: Index::new(6),
            },
        ),
        (
            4,
            Op::PushString {
                value: Index::new(7),
            },
        ),
        (
            5,
            Op::PushInt {
                value: Index::new(1),
            },
        ),
    ] {
        let mut writer = Writer::new(&mut code);
        writer.write_op(&Op::GetLocal { index: 0 }).unwrap();
        writer.write_op(&op).unwrap();
        writer
            .write_op(&Op::SetProperty {
                index: Index::new(field),
            })
            .unwrap();
    }
    let method = Index::new(0);
    let abc = AbcFile {
        minor_version: 16,
        major_version: 46,
        constant_pool: ConstantPool {
            strings: [
                "Stage",
                "__setProp_door_Scene1_main_0",
                "tCell",
                "tPad",
                "tID",
                "Hall",
                "Left",
            ]
            .into_iter()
            .map(|s| s.as_bytes().to_vec())
            .collect(),
            namespaces: vec![Namespace::Package(Index::new(0))],
            multinames: (1..=5)
                .map(|i| Multiname::QName {
                    namespace: Index::new(1),
                    name: Index::new(i),
                })
                .collect(),
            ints: vec![501],
            uints: vec![],
            doubles: vec![],
            namespace_sets: vec![],
        },
        methods: vec![Method {
            name: Index::new(2),
            params: vec![],
            return_type: Index::new(0),
            flags: MethodFlags::empty(),
            body: None,
        }],
        instances: vec![Instance {
            name: Index::new(1),
            super_name: Index::new(0),
            is_sealed: false,
            is_final: false,
            is_interface: false,
            protected_namespace: None,
            interfaces: vec![],
            init_method: method,
            traits: vec![Trait {
                name: Index::new(2),
                kind: TraitKind::Method { disp_id: 0, method },
                metadata: vec![],
                is_final: false,
                is_override: false,
            }],
        }],
        classes: vec![Class {
            init_method: method,
            traits: vec![],
        }],
        method_bodies: vec![MethodBody {
            method,
            max_stack: 2,
            num_locals: 1,
            init_scope_depth: 0,
            max_scope_depth: 0,
            code,
            exceptions: vec![],
            traits: vec![],
        }],
        scripts: vec![],
        metadata: vec![],
    };
    let mut output = Vec::new();
    Writer::new(&mut output).write(abc).unwrap();
    output
}

fn map_bytes() -> Vec<u8> {
    let abc = setters();
    let label = |name| {
        Tag::FrameLabel(swf::FrameLabel {
            label: SwfStr::from_utf8_str(name),
            is_anchor: false,
        })
    };
    let place = |depth| {
        Tag::PlaceObject(Box::new(swf::PlaceObject {
            version: 2,
            action: swf::PlaceObjectAction::Place(depth),
            depth,
            matrix: Some(swf::Matrix::translate(
                Twips::from_pixels(160.),
                Twips::from_pixels(310.),
            )),
            name: Some(SwfStr::from_utf8_str("Spawn")),
            color_transform: None,
            ratio: None,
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
        }))
    };
    let tags = [
        Tag::SymbolClass(
            ["example.Stage", "example.Pad_1", "example.Scenery"]
                .into_iter()
                .enumerate()
                .map(|(i, name)| swf::SymbolClassLink {
                    id: i as u16,
                    class_name: SwfStr::from_utf8_str(name),
                })
                .collect(),
        ),
        Tag::DoAbc(&abc),
        label("Enter"),
        place(1),
        place(2),
        Tag::ShowFrame,
        Tag::RemoveObject(swf::RemoveObject {
            depth: 1,
            character_id: None,
        }),
        label("Hall"),
        Tag::ShowFrame,
        label("Enter"),
        Tag::ShowFrame,
    ];
    let header = swf::Header {
        compression: swf::Compression::Zlib,
        num_frames: 3,
        ..swf::Header::default_with_swf_version(10)
    };
    let mut bytes = Vec::new();
    swf::write_swf(&header, &tags, &mut bytes).unwrap();
    bytes
}

#[test]
fn root_labels_filter_stage_pads_and_resolve_door_setters() {
    let map = MapFile::parse(&map_bytes()).unwrap();
    assert_eq!(map.cells.len(), 2);
    let cell = map.cell("Enter").unwrap();
    assert_eq!(cell.pads.len(), 1);
    assert_eq!(cell.pads[0].name, "Spawn");
    assert_eq!(cell.pads[0].position, Position { x: 160., y: 310. });
    let door = &cell.doors[0];
    assert_eq!(
        (door.id, door.cell.as_str(), door.pad.as_str()),
        (501, "Hall", "Left")
    );
    assert!(map.cell("Hall").unwrap().pads.is_empty());
    assert!(map.cell("Hall").unwrap().doors.is_empty());
    assert!(MapFile::parse(b"not a map").is_none());
    assert!(MapFile::parse(b"CWS\x0a\xff\xff\xff\xff").is_none());
}
