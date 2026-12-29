use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use flate2::Compression;
use flate2::write::{DeflateEncoder, ZlibEncoder};
use mira_protocol::wire::{XmlUser, redacted};
use mira_protocol::{
    AreaId, DecodeError, EntityId, FrameTooLong, Framer, MAX_FRAME_BYTES, Message, parse, unpack,
};
use serde::Deserialize;

#[test]
fn replay_every_frame_in_both_directions() {
    for (name, fixture) in [
        ("login", include_str!("fixtures/login.wire")),
        ("bank", include_str!("fixtures/bank.wire")),
        ("quest", include_str!("fixtures/quest.wire")),
        ("combat", include_str!("fixtures/combat.wire")),
        ("enhance", include_str!("fixtures/enhance.wire")),
        ("drops", include_str!("fixtures/drops.wire")),
        ("merge", include_str!("fixtures/merge.wire")),
    ] {
        let mut framer = Framer::default();
        assert!(!fixture.is_empty());
        for (i, line) in fixture.lines().enumerate() {
            let (direction, packet) = line.split_once(' ').unwrap();
            assert!(matches!(direction, "<" | ">"));
            let mut count = 0;
            framer
                .push(format!("{packet}\0").as_bytes(), |frame| {
                    count += 1;
                    let text = unpack(frame).unwrap();
                    assert_eq!(packet, text);
                    parse(&text).unwrap_or_else(|error| panic!("{name} line {}: {error}", i + 1));
                })
                .unwrap();
            assert_eq!(count, 1);
        }
    }
}

#[test]
fn fragmented_reads_skip_empty_frames_and_keep_the_tail() {
    let mut framer = Framer::default();
    let mut frames = Vec::new();
    for part in [b"\0a\0\0bc".as_slice(), b"", b"d\0e\0f", b"\0"] {
        framer
            .push(part, |frame| frames.push(unpack(frame).unwrap()))
            .unwrap();
    }
    assert_eq!(frames, ["a", "bcd", "e", "f"]);
}

#[test]
fn limit_applies_per_frame_including_the_tail_and_compressed_input() {
    let mut framer = Framer::default();
    let mut large = vec![b'Z'; MAX_FRAME_BYTES];
    framer.push(&large, |_| panic!()).unwrap();
    let mut sizes = vec![];
    framer.push(b"\0ok\0", |f| sizes.push(f.len())).unwrap();
    assert_eq!(sizes, [MAX_FRAME_BYTES, 2]);
    framer.push(&large, |_| panic!()).unwrap();
    assert_eq!(framer.push(b"x", |_| panic!()), Err(FrameTooLong));
    large.push(b'X');
    assert_eq!(unpack(&large), Err(DecodeError::TooLarge));
    large.push(0);
    assert_eq!(framer.push(&large, |_| panic!()), Err(FrameTooLong));
}

#[test]
fn compressed_frames_allow_zlib_raw_deflate_and_omitted_padding() {
    let packet = "%xt%server%-1%hello!%";
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut raw = DeflateEncoder::new(Vec::new(), Compression::fast());
    z.write_all(packet.as_bytes()).unwrap();
    raw.write_all(packet.as_bytes()).unwrap();
    for bytes in [z.finish().unwrap(), raw.finish().unwrap()] {
        for encoding in [STANDARD, STANDARD_NO_PAD] {
            let frame = format!("Z{}", encoding.encode(&bytes));
            assert_eq!(unpack(frame.as_bytes()).unwrap(), packet);
        }
        let truncated = format!("Z{}", STANDARD.encode(&bytes[..bytes.len() / 2]));
        assert_eq!(unpack(truncated.as_bytes()), Err(DecodeError::Inflate));
    }
    assert_eq!(unpack(b"Z!"), Err(DecodeError::Base64));
    assert_eq!(unpack(b"\xff"), Err(DecodeError::Utf8));
}

#[test]
fn neither_compression_format_can_exceed_the_output_cap() {
    let data = vec![b'a'; MAX_FRAME_BYTES + 1];
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut raw = DeflateEncoder::new(Vec::new(), Compression::fast());
    z.write_all(&data).unwrap();
    raw.write_all(&data).unwrap();
    for bytes in [z.finish().unwrap(), raw.finish().unwrap()] {
        let frame = format!("Z{}", STANDARD.encode(bytes));
        assert_eq!(unpack(frame.as_bytes()), Err(DecodeError::TooLarge));
    }
}

#[test]
fn xml_keeps_all_valid_users_and_concatenates_name_chunks() {
    let packet = "<msg t='sys'><body action='joinOK' r='12'><uLs r='12'>\
        <u i='1'><n>A&amp;<![CDATA[B <]]> C</n></u><u i='bad'><n>Skip</n></u>\
        <u i='3'><n><![CDATA[X]]><![CDATA[Y]]></n></u></uLs></body></msg>";
    let Message::Xml(msg) = parse(packet).unwrap() else {
        panic!()
    };
    assert_eq!(msg.action, "joinOK");
    assert_eq!(msg.room, Some(AreaId(12)));
    assert_eq!(
        msg.users,
        [
            XmlUser {
                id: EntityId(1),
                name: Some("A&B < C".into())
            },
            XmlUser {
                id: EntityId(3),
                name: Some("XY".into())
            },
        ]
    );
    for (action, body) in [
        ("apiOK", ""),
        ("apiKO", ""),
        ("logout", ""),
        ("logKO", "<error msg='Rejected'/>"),
        ("uER", "<u i='3'><n>XY</n></u>"),
        ("userGone", "<user id='3'/>"),
    ] {
        let packet = format!("<msg><body action='{action}' r='0'>{body}</body></msg>");
        let Message::Xml(msg) = parse(&packet).unwrap() else {
            panic!()
        };
        assert_eq!(msg.action, action);
        match action {
            "userGone" | "uER" => assert_eq!(msg.users[0].id, EntityId(3)),
            "logKO" => assert_eq!(msg.error.as_deref(), Some("Rejected")),
            _ => assert!(msg.users.is_empty()),
        }
    }
}

#[test]
fn json_borrows_the_original_object_for_typed_deserialization() {
    #[derive(Deserialize)]
    struct Combat {
        m: std::collections::HashMap<mira_protocol::MonMapId, Health>,
    }
    #[derive(Deserialize)]
    struct Health {
        #[serde(rename = "intHP")]
        hp: i32,
    }
    for command in ["cb", "ct"] {
        let object = format!(r#"{{"m":{{"7":{{"intHP":0}}}}, "cmd":"{command}"}}"#);
        let packet = format!(r#"{{"b":{{"o":{object},"r":-1}},"t":"xt"}}"#);
        let Message::Json { cmd, data } = parse(&packet).unwrap() else {
            panic!()
        };
        assert_eq!(cmd, command);
        assert_eq!(data.get(), object);
        assert_eq!(
            data.get().as_ptr(),
            packet[packet.find(&object).unwrap()..].as_ptr()
        );
        let combat: Combat = serde_json::from_str(data.get()).unwrap();
        assert_eq!(combat.m[&mira_protocol::MonMapId(7)].hp, 0);
    }
}

#[test]
fn xt_preserves_positions_for_optional_and_unknown_arguments() {
    for (packet, command, args) in [
        (
            "%xt%loginResponse%-1%false%-1%%requires AQW game version 5.40%",
            "loginResponse",
            &["false", "-1", "", "requires AQW game version 5.40"][..],
        ),
        ("%xt%multiLoginWarning%-1%", "multiLoginWarning", &[]),
        ("%xt%logoutWarning%-1%%5%", "logoutWarning", &["", "5"]),
        ("%xt%mtls%-1%1%intHP:0%", "mtls", &["1", "intHP:0"]),
        ("%xt%respawnMon%-1%1,2%", "respawnMon", &["1,2"]),
        ("%xt%mtcid%-1%7%extra%%", "mtcid", &["7", "extra", ""]),
        ("%xt%zm%restRequest%1%%", "restRequest", &[""]),
    ] {
        let Message::Xt(xt) = parse(packet).unwrap() else {
            panic!()
        };
        assert_eq!(xt.cmd, command);
        assert_eq!(xt.args().collect::<Vec<_>>(), args);
        assert_eq!(xt.arg(0), args.first().copied());
    }
}

#[test]
fn malformed_diagnostics_never_echo_payloads() {
    for packet in [
        "<msg><body action='login'><pword>private</pword>",
        "<msg><body action='uER'><u i='1'><n>&private;</n></u></body></msg>",
        r#"{"t":"xt","b":{"o":{"strEmail":"private","strIP":"private","sToken":"private"}}"#,
        r#"{"t":"xt","b":{"o":{"cmd":{"private":1}}}}"#,
        r#"{"t":"xt","b":{"o":["private"]}}"#,
        r#"{"t":"private","b":{"o":{"cmd":"ct"}}}"#,
        "%xt%chatm%private%zone~private%",
        "%xt%%-1%private%",
        "private",
    ] {
        let error = parse(packet).err().unwrap();
        let diagnostic = format!("{error} {error:?} {}", redacted(packet.as_bytes()));
        assert!(!diagnostic.contains("private"));
    }
}

#[test]
fn nested_commands_and_varying_item_shapes_preserve_the_outer_payload() {
    for (expected, body) in [
        (
            "seia",
            r#"{"iRes":1,"o":{"cmd":"inner","iQty":4},"cmd":"seia"}"#,
        ),
        (
            "aura+",
            r#"{"cmd":"aura+","tInf":"p:101","auras":[{"nam":"Shield","dur":3}]}"#,
        ),
        (
            "aura-",
            r#"{"cmd":"aura-","tInf":"p:101","aura":{"nam":"Shield"}}"#,
        ),
        (
            "loadBank",
            r#"{"cmd":"loadBank","bitSuccess":1,"items":[null,{"ItemID":"5","bCoins":0}]}"#,
        ),
        (
            "bankSwapInv",
            r#"{"cmd":"bankSwapInv","invItemID":4,"bankItemID":5}"#,
        ),
        (
            "sellItem",
            r#"{"cmd":"sellItem","CharItemID":7001,"iQty":2,"intAmount":10,"bCoins":0}"#,
        ),
        (
            "removeItem",
            r#"{"cmd":"removeItem","CharItemID":7002,"bBank":true}"#,
        ),
        (
            "wearItem",
            r#"{"cmd":"wearItem","ItemID":6,"strES":"he","uid":101}"#,
        ),
        (
            "wearLoadout",
            r#"{"cmd":"wearLoadout","costume":{"he":{"ItemID":6}}}"#,
        ),
        (
            "loadHairShop",
            r#"{"cmd":"loadHairShop","HairShopID":5,"items":[]}"#,
        ),
        (
            "addItems",
            r#"{"cmd":"addItems","items":[{"ItemID":"8","bTemp":true,"iQty":2,"iQtyNow":7}]}"#,
        ),
        (
            "loadShop",
            r#"{"cmd":"loadShop","shopinfo":{"items":[{"ItemID":3,"iQty":2,"TokID":7,"TokQty":4}]}}"#,
        ),
        (
            "getQuests",
            r#"{"cmd":"getQuests","quests":{"9":{"reqd":[{"ItemID":3,"iQty":2}],"oReqd":{"3":{"ItemID":"3"}}}}}"#,
        ),
    ] {
        let packet = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{body}}}}}"#);
        let Message::Json { cmd, data } = parse(&packet).unwrap() else {
            panic!()
        };
        assert_eq!(cmd, expected);
        assert_eq!(data.get(), body);
    }
}
