use mira_protocol::swf_scan::*;
use mira_protocol::{MapItemId, QuestId};
use swf::PlaceObjectAction::*;
use swf::avm2::types::*;
use swf::avm2::write::Writer;
use swf::{
    Compression, DefineSceneAndFrameLabelData, DoAbc2, DoAbc2Flag, FrameLabel, FrameLabelData,
    Header, Matrix, PlaceObject, PlaceObjectAction, RemoveObject, Sprite, SwfStr, SymbolClassLink,
    Tag, Twips,
};

fn movie(compression: Compression, tags: &[Tag]) -> Vec<u8> {
    let header = Header {
        compression,
        num_frames: tags.iter().filter(|t| matches!(t, Tag::ShowFrame)).count() as u16,
        ..Header::default_with_swf_version(15)
    };
    let mut bytes = vec![];
    swf::write_swf(&header, tags, &mut bytes).unwrap();
    bytes
}

fn abc(names: &[&str]) -> AbcFile {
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

fn method(file: &mut AbcFile, name: u32, ops: &[Op]) {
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

fn field(name: u32, kind: TraitKind) -> Trait {
    Trait {
        name: Index::new(name),
        kind,
        metadata: vec![],
        is_final: false,
        is_override: false,
    }
}

fn bytes(file: AbcFile) -> Vec<u8> {
    let mut bytes = vec![];
    Writer::new(&mut bytes).write(file).unwrap();
    bytes
}

fn do_abc(data: &[u8]) -> Tag<'_> {
    Tag::DoAbc2(DoAbc2 {
        flags: DoAbc2Flag::LAZY_INITIALIZE,
        name: SwfStr::from_utf8_str("main"),
        data,
    })
}

#[test]
fn version_defaults_survive_all_three_compression_formats() {
    let mut file = abc(&["vParam", "5.40"]);
    method(&mut file, 0, &[]);
    file.scripts[0].traits.push(field(
        1,
        TraitKind::Slot {
            slot_id: 1,
            type_name: Index::new(0),
            value: Some(DefaultValue::String(Index::new(2))),
        },
    ));
    let data = bytes(file);
    for compression in [Compression::None, Compression::Zlib, Compression::Lzma] {
        let swf = movie(compression, &[Tag::DoAbc(&data), Tag::ShowFrame]);
        assert_eq!(extract_game_version(&swf).as_deref(), Ok("5.40"));
    }
}

fn push(index: u32) -> Op {
    Op::PushString {
        value: Index::new(index),
    }
}
fn set(index: u32) -> Op {
    Op::SetProperty {
        index: Index::new(index),
    }
}
fn get(index: u32) -> Op {
    Op::GetProperty {
        index: Index::new(index),
    }
}
fn int(value: i16) -> Op {
    Op::PushShort { value }
}

#[test]
fn version_requires_a_valid_string_assigned_to_the_right_property() {
    for assign in [
        set(1),
        Op::InitProperty {
            index: Index::new(1),
        },
    ] {
        let mut file = abc(&["vParam", "5.2.3", "5.02", "other"]);
        method(&mut file, 0, &[push(3), set(4), push(2), set(1)]);
        let invalid = bytes(file.clone());
        let swf = movie(Compression::Zlib, &[do_abc(&invalid)]);
        assert_eq!(extract_game_version(&swf), Err(SwfError::NoVersion));
        method(
            &mut file,
            0,
            &[push(3), Op::CoerceS, Op::DebugLine { line_num: 1 }, assign],
        );
        let valid = bytes(file);
        let swf = movie(Compression::Zlib, &[Tag::DoAbc(b"bad"), do_abc(&valid)]);
        assert_eq!(extract_game_version(&swf).as_deref(), Ok("5.02"));
    }
}

fn label(name: &str) -> Tag<'_> {
    Tag::FrameLabel(FrameLabel {
        label: SwfStr::from_utf8_str(name),
        is_anchor: false,
    })
}

fn place(
    version: u8,
    depth: u16,
    action: PlaceObjectAction,
    name: Option<&str>,
    x: Option<i32>,
) -> Tag<'_> {
    Tag::PlaceObject(Box::new(PlaceObject {
        version,
        action,
        depth,
        name: name.map(SwfStr::from_utf8_str),
        matrix: x.map(|x| Matrix::translate(Twips::new(x), Twips::new(-100))),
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
}

#[test]
fn root_cells_capture_named_pads_after_display_list_changes() {
    let tags = [
        Tag::DefineSprite(Sprite {
            id: 42,
            num_frames: 1,
            tags: vec![label("Nested"), Tag::ShowFrame],
        }),
        Tag::DefineSceneAndFrameLabelData(DefineSceneAndFrameLabelData {
            scenes: vec![],
            frame_labels: vec![FrameLabelData {
                frame_num: 1,
                label: SwfStr::from_utf8_str("Hall"),
            }],
        }),
        label("Enter"),
        place(1, 1, Place(1), None, Some(205)),
        place(2, 1, Modify, Some("Spawn"), None),
        place(2, 2, Place(2), Some("Right"), Some(300)),
        place(2, 3, Place(3), Some("Fake"), None),
        Tag::ShowFrame,
        place(3, 1, Replace(2), None, Some(600)),
        place(2, 2, Modify, None, Some(510)),
        Tag::ShowFrame,
        label("Empty"),
        Tag::RemoveObject(RemoveObject {
            depth: 1,
            character_id: Some(2),
        }),
        Tag::RemoveObject(RemoveObject {
            depth: 2,
            character_id: None,
        }),
        Tag::ShowFrame,
        label("ENTER"),
        Tag::ShowFrame,
        Tag::SymbolClass(vec![
            SymbolClassLink {
                id: 1,
                class_name: SwfStr::from_utf8_str("Pad_1"),
            },
            SymbolClassLink {
                id: 2,
                class_name: SwfStr::from_utf8_str("map.Pad_12"),
            },
            SymbolClassLink {
                id: 3,
                class_name: SwfStr::from_utf8_str("map.Pad_12x"),
            },
        ]),
    ];
    let map = scan_map(&movie(Compression::Zlib, &tags)).unwrap();
    assert_eq!(
        map.cells
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Enter", "Hall", "Empty"]
    );
    assert_eq!(map.cell("enter").unwrap().frame, 0);
    let spawn = map.pad("ENTER", "spawn").unwrap();
    assert_eq!((spawn.x, spawn.y), (10.25, -5.0));
    assert_eq!(map.pad("hall", "Spawn").unwrap().x, 30.0);
    assert_eq!(map.pad("Hall", "Right").unwrap().x, 25.5);
    assert!(map.pad("Enter", "Fake").is_none());
    assert!(map.pad("Empty", "Spawn").is_none());
    assert!(map.pad("Empty", "Right").is_none());
}

#[test]
fn doors_use_trait_and_method_names_with_frame_local_targets() {
    let mut file = abc(&[
        "Main",
        "__setProp_door_Scene_0",
        "__setProp_ia8_Scene_1",
        "tCell",
        "tPad",
        "tID",
        "Hall",
        "Left",
        "ia8",
        "door",
    ]);
    method(
        &mut file,
        0,
        &[
            get(10),
            push(7),
            set(4),
            get(10),
            push(8),
            set(5),
            get(10),
            int(35),
            set(6),
        ],
    );
    method(
        &mut file,
        3,
        &[
            get(9),
            push(7),
            set(4),
            get(9),
            push(8),
            set(5),
            get(10),
            int(6),
            set(6),
        ],
    );
    file.instances.push(Instance {
        name: Index::new(1),
        super_name: Index::new(0),
        protected_namespace: None,
        interfaces: vec![],
        init_method: Index::new(0),
        traits: vec![field(
            2,
            TraitKind::Method {
                disp_id: 1,
                method: Index::new(0),
            },
        )],
        is_sealed: false,
        is_final: false,
        is_interface: false,
    });
    file.classes.push(Class {
        init_method: Index::new(0),
        traits: vec![],
    });
    let data = bytes(file);
    let map = scan_map(&movie(
        Compression::None,
        &[
            do_abc(&data),
            label("Enter"),
            Tag::ShowFrame,
            label("Boss"),
            Tag::ShowFrame,
        ],
    ))
    .unwrap();
    let door = map.door("enter", 35).unwrap();
    assert_eq!((door.cell.as_str(), door.pad.as_str()), ("Hall", "Left"));
    assert!(map.door("Boss", 35).is_none());
    assert_eq!(map.door("Boss", 8).unwrap().id, 8);
    assert!(map.door("Boss", 6).is_none());
}

#[test]
fn map_items_pair_with_same_object_properties_and_nearest_quest_checks() {
    let mut file = abc(&[
        "mapItem",
        "itemdrop",
        "intQuest",
        "questnum",
        "getMapItem",
        "isQuestInProgress",
        "first",
        "second",
    ]);
    let check = Op::CallProperty {
        index: Index::new(6),
        num_args: 1,
    };
    let collect = Op::CallPropVoid {
        index: Index::new(5),
        num_args: 1,
    };
    method(
        &mut file,
        0,
        &[
            get(7),
            int(8),
            set(1),
            get(8),
            int(9),
            set(2),
            get(8),
            int(42),
            set(3),
            get(7),
            int(51),
            set(4),
            int(3),
            check.clone(),
            int(15),
            collect.clone(),
            Op::PushInt {
                value: Index::new(1),
            },
            check,
            Op::PushDouble {
                value: Index::new(1),
            },
            collect.clone(),
            int(7),
            Op::GetLocal { index: 1 },
            collect.clone(),
        ],
    );
    method(&mut file, 0, &[Op::PushByte { value: 18 }, collect]);
    let data = bytes(file);
    let map = scan_map(&movie(
        Compression::Zlib,
        &[Tag::DoAbc(&data), Tag::ShowFrame],
    ))
    .unwrap();
    let pairs: Vec<_> = map.items.iter().map(|it| (it.id, it.quest)).collect();
    assert_eq!(
        pairs,
        [
            (MapItemId(8), Some(QuestId(51))),
            (MapItemId(9), Some(QuestId(42))),
            (MapItemId(15), Some(QuestId(3))),
            (MapItemId(123), Some(QuestId(70_000))),
            (MapItemId(18), None)
        ]
    );
}

#[test]
fn invalid_paths_and_oversized_files_are_rejected_at_the_boundary() {
    assert!(valid_game_filename("Game45r1.swf"));
    assert!(valid_map_filename("Area/town-Map_1.swf"));
    assert!(!valid_game_filename("Area/Game.swf"));
    for bad in [
        "",
        "/map.swf",
        "x://map.swf",
        "../map.swf",
        "x/../map.swf",
        "x?y.swf",
        "x#y.swf",
        "x\ny.swf",
        "x\0.swf",
        "a\\b.swf",
        "%2e%2e/x.swf",
        "map.txt",
    ] {
        assert!(!valid_map_filename(bad));
        assert!(!valid_game_filename(bad));
    }
    let mut header = *b"ZWS\x0f\0\0\0\0";
    header[4..].copy_from_slice(&(MAX_SWF_BYTES as u32 + 1).to_le_bytes());
    assert_eq!(extract_game_version(&header), Err(SwfError::TooLarge));
    assert!(matches!(scan_map(b"bad"), Err(SwfError::Invalid)));
}
