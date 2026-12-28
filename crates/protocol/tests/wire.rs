use std::{borrow::Cow, io::Write};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use flate2::{
    Compression,
    write::{DeflateEncoder, ZlibEncoder},
};
use mira_protocol::{CtPacket, MonMapId, wire::*};

#[test]
fn borrows_contiguous_frames_and_assembles_split_frames_once() {
    let mut framer = Framer::default();
    let source = b"\0first\0par";
    let mut bytes = &source[..];
    let first = framer.next(&mut bytes).unwrap().unwrap();
    assert_eq!(first.as_ptr(), source[1..].as_ptr());
    assert_eq!(first, b"first");
    assert!(matches!(unpack(first), Ok(Cow::Borrowed("first"))));
    assert_eq!(framer.next(&mut bytes), Ok(None));
    let mut bytes = &b"t\0last\0"[..];
    assert_eq!(framer.next(&mut bytes).unwrap().unwrap(), b"part");
    assert_eq!(framer.next(&mut bytes).unwrap().unwrap(), b"last");
    assert_eq!(framer.next(&mut bytes), Ok(None));
}

#[test]
fn rejects_an_oversize_chunk_before_consuming_or_appending_it() {
    let mut framer = Framer::default();
    let huge = vec![b'A'; MAX_FRAME + 1];
    let mut prefix = &b"ab"[..];
    assert_eq!(framer.next(&mut prefix), Ok(None));
    let mut bytes = &huge[..];
    assert_eq!(framer.next(&mut bytes), Err(Error::TooLarge));
    assert_eq!(bytes.len(), huge.len());
    assert_eq!(framer.next(&mut &b"\0"[..]).unwrap().unwrap(), b"ab");
    let mut compressed = huge;
    compressed[0] = b'Z';
    assert_eq!(unpack(&compressed), Err(Error::TooLarge));
}

#[test]
fn accepts_unpadded_base64_and_limits_inflation() {
    for text in ["%xt%foo%1%", "%xt%foo%1%a%", "%xt%foo%1%abc%"] {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(text.as_bytes()).unwrap();
        let mut raw = DeflateEncoder::new(Vec::new(), Compression::fast());
        raw.write_all(text.as_bytes()).unwrap();
        for payload in [z.finish().unwrap(), raw.finish().unwrap()] {
            for engine in [STANDARD, STANDARD_NO_PAD] {
                assert_eq!(
                    unpack(format!("Z{}", engine.encode(&payload)).as_bytes()).unwrap(),
                    text
                );
            }
        }
    }
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(&vec![0; MAX_FRAME + 1]).unwrap();
    assert_eq!(
        unpack(format!("Z{}", STANDARD.encode(z.finish().unwrap())).as_bytes()),
        Err(Error::TooLarge)
    );
}

#[test]
fn system_messages_join_text_and_cdata_and_decode_entities_once() {
    let Packet::System(info) = parse(
        "<msg><body action='uER'><u i='72'><n>A &amp; <![CDATA[B <]]> C&#33;</n></u></body></msg>",
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(info.action, "uER");
    assert_eq!(info.user, Some(72));
    assert_eq!(info.name, "A & B < C!");
    let Packet::System(info) = parse("<body action='userGone'><user id='123'/></body>").unwrap()
    else {
        panic!()
    };
    assert_eq!(info.user, Some(123));
}

#[test]
fn xt_preserves_empty_arguments_and_rejects_embedded_delimiters() {
    let Packet::Xt(fields) = parse("%xt%uotls%44%User%%additional%").unwrap() else {
        panic!()
    };
    assert_eq!(fields.room, "44");
    assert_eq!(fields.arg(0), Some("User"));
    assert_eq!(fields.arg(1), Some(""));
    assert_eq!(fields.arg(2), Some("additional"));
    assert_eq!(xt("cmd", 1, &["logout"]).unwrap(), "%xt%zm%cmd%1%logout%");
    for bad in ["bob%1", "bob\0"] {
        assert_eq!(xt("cmd", 1, &["goto", bad]), Err(Error::Xt));
        assert_eq!(xt(bad, 1, &[]), Err(Error::Xt));
    }
}

#[test]
fn errors_carry_no_input_across_the_logging_boundary() {
    for input in [
        "<msg token='secret'>&chat",
        "{\"pword\":\"secret\",\"chat\":",
        "%xt%%secret%chat%",
    ] {
        let Err(error) = parse(input) else { panic!() };
        let diagnostic = format!("{error}: {error:?}");
        assert!(!diagnostic.contains("secret"));
        assert!(!diagnostic.contains("chat"));
        assert!(diagnostic.len() < 64);
    }
}

#[test]
fn combat_numbers_and_partial_sections_are_independent() {
    let packet:CtPacket = serde_json::from_str(r#"{
        "m":{"6":{"intHP":"0"},"8":{"intState":"0"},"9":{"intHP":null,"intState":2}},
        "p":{"a":{"intMP":"NaN","intHP":"+inf","intHPMax":"-Infinity"},"b":{"intHP":" 25 ","intMP":null}},
        "anims":[{"msg":["first",null,"last"]}],"sara":false,"a":null
    }"#).unwrap();
    assert_eq!(packet.deaths(), vec![MonMapId(6), MonMapId(8)]);
    let a = packet.players["a"].unwrap();
    assert_eq!((a.hp, a.mp, a.max_hp), (None, None, None));
    assert_eq!(packet.players["b"].unwrap().hp, Some(25));
    assert_eq!(packet.messages().next(), Some(("first,,last", None)));
    assert!(packet.sara.is_empty());
}
