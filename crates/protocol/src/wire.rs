use std::borrow::Cow;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use flate2::{Decompress, FlushDecompress, Status};
use quick_xml::events::{BytesStart, Event};
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::{AreaId, EntityId, MAX_FRAME_BYTES};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("message exceeds {MAX_FRAME_BYTES} bytes")]
    TooLarge,
    #[error("invalid base64")]
    Base64,
    #[error("invalid compressed stream")]
    Inflate,
    #[error("invalid UTF-8")]
    Utf8,
    #[error("unrecognized wire format")]
    UnknownFormat,
    #[error("malformed XML at byte {0}")]
    Xml(u64),
    #[error("malformed JSON at line {line}, column {column}")]
    Json { line: usize, column: usize },
    #[error("missing XT envelope or command")]
    Envelope,
    #[error("malformed XT header")]
    Xt,
}

impl From<serde_json::Error> for DecodeError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json {
            line: error.line(),
            column: error.column(),
        }
    }
}

pub fn redacted(frame: &[u8]) -> String {
    let kind = match frame.first() {
        Some(b'<') => "XML",
        Some(b'{') => "JSON",
        Some(b'%') => "XT",
        Some(b'Z') => "compressed",
        _ => "unknown",
    };
    format!("{kind} ({} bytes, redacted)", frame.len())
}

pub fn unpack(frame: &[u8]) -> Result<String, DecodeError> {
    if frame.len() > MAX_FRAME_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let Some(encoded) = frame.strip_prefix(b"Z") else {
        return str::from_utf8(frame)
            .map(str::to_owned)
            .map_err(|_| DecodeError::Utf8);
    };
    let base64 = if encoded.ends_with(b"=") {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    let bytes = base64.decode(encoded).map_err(|_| DecodeError::Base64)?;
    let mut out = Vec::new();
    match inflate(&bytes, true, &mut out) {
        Err(DecodeError::Inflate) => {
            out.clear();
            inflate(&bytes, false, &mut out)?;
        }
        result => result?,
    }
    String::from_utf8(out).map_err(|_| DecodeError::Utf8)
}

fn inflate(bytes: &[u8], zlib: bool, out: &mut Vec<u8>) -> Result<(), DecodeError> {
    let mut decoder = Decompress::new(zlib);
    let mut buf = [0; 8192];
    loop {
        let start = decoder.total_in() as usize;
        let status = decoder
            .decompress(&bytes[start..], &mut buf, FlushDecompress::None)
            .map_err(|_| DecodeError::Inflate)?;
        let written = decoder.total_out() as usize - out.len();
        if written > MAX_FRAME_BYTES - out.len() {
            return Err(DecodeError::TooLarge);
        }
        out.extend_from_slice(&buf[..written]);
        if status == Status::StreamEnd {
            return Ok(());
        }
        if written == 0 && decoder.total_in() as usize == start {
            return Err(DecodeError::Inflate);
        }
    }
}

pub enum Message<'a> {
    Xml(XmlMessage),
    Json {
        cmd: Cow<'a, str>,
        data: &'a RawValue,
    },
    Xt(XtMessage<'a>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct XmlMessage {
    pub action: String,
    pub room: Option<AreaId>,
    pub users: Vec<XmlUser>,
    pub error: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct XmlUser {
    pub id: EntityId,
    pub name: Option<String>,
}

pub struct XtMessage<'a> {
    pub cmd: &'a str,
    pub room: AreaId,
    args: &'a str,
}

impl<'a> XtMessage<'a> {
    pub fn args(&self) -> impl Iterator<Item = &'a str> {
        self.args.split_terminator('%')
    }

    pub fn arg(&self, index: usize) -> Option<&'a str> {
        self.args().nth(index)
    }

    pub fn cell_and_pad(&self) -> Option<(&'a str, &'a str)> {
        let mut args = self.args();
        let cell = args.next()?;
        let pad = args.next()?;
        (!cell.is_empty() && !pad.is_empty()).then_some((cell, pad))
    }
}

pub fn xt_login_success(value: &str) -> Option<bool> {
    match value {
        "1" | "true" | "True" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

pub fn xt_afk(value: &str) -> Option<bool> {
    value.parse().ok()
}

pub fn xt_leaf(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.split(',').filter_map(|field| field.split_once(':'))
}

pub fn parse(text: &str) -> Result<Message<'_>, DecodeError> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(DecodeError::TooLarge);
    }
    match text.as_bytes().first() {
        Some(b'<') => xml(text).map(Message::Xml),
        Some(b'{') => json(text),
        Some(b'%') => xt(text).map(Message::Xt),
        _ => Err(DecodeError::UnknownFormat),
    }
}

pub(crate) enum Outbound {
    Other,
    Walk,
    Aggro,
    Gar { priority: bool },
}

// Raw sends are passthrough. Both gar forms consume an action ID, but only
// the long XT form gets special scheduling.
pub(crate) fn outbound(text: &str) -> Outbound {
    let Some(payload) = text.strip_prefix("%xt%") else {
        return Outbound::Other;
    };
    let long = payload.strip_prefix("zm%");
    if let Some(fields) = long.unwrap_or(payload).strip_prefix("gar%") {
        // Skip the room and action ID without scanning the target list.
        let priority = long.is_some()
            && fields
                .splitn(3, '%')
                .nth(2)
                .is_some_and(|targets| targets.starts_with("i1>"));
        return Outbound::Gar { priority };
    }
    match long {
        Some(body) if body.starts_with("mv%") => Outbound::Walk,
        Some(body) if body.starts_with("aggroMon%") => Outbound::Aggro,
        _ => Outbound::Other,
    }
}

fn xt(text: &str) -> Result<XtMessage<'_>, DecodeError> {
    let payload = text.strip_prefix("%xt%").ok_or(DecodeError::Xt)?;
    let payload = payload.strip_prefix("zm%").unwrap_or(payload);
    let (cmd, tail) = payload.split_once('%').ok_or(DecodeError::Xt)?;
    let (room, args) = tail.split_once('%').ok_or(DecodeError::Xt)?;
    if cmd.is_empty() || !args.is_empty() && !args.ends_with('%') {
        return Err(DecodeError::Xt);
    }
    let room = AreaId(room.parse().map_err(|_| DecodeError::Xt)?);
    Ok(XtMessage { cmd, room, args })
}

fn json(text: &str) -> Result<Message<'_>, DecodeError> {
    #[derive(Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)]
        t: Cow<'a, str>,
        #[serde(borrow)]
        b: Body<'a>,
    }

    #[derive(Deserialize)]
    struct Body<'a> {
        #[serde(borrow)]
        o: &'a RawValue,
    }

    #[derive(Deserialize)]
    struct Command<'a> {
        #[serde(borrow)]
        cmd: Cow<'a, str>,
    }

    let envelope: Envelope = serde_json::from_str(text)?;
    let data = envelope.b.o;
    if envelope.t != "xt" || !data.get().starts_with('{') {
        return Err(DecodeError::Envelope);
    }
    let Command { cmd } = serde_json::from_str(data.get())?;
    if cmd.is_empty() {
        return Err(DecodeError::Envelope);
    }
    Ok(Message::Json { cmd, data })
}

fn attr(tag: &BytesStart<'_>, key: &str) -> Result<Option<String>, quick_xml::Error> {
    tag.try_get_attribute(key)?
        .map(|attr| attr.unescape_value().map(Cow::into_owned))
        .transpose()
}

fn xml(text: &str) -> Result<XmlMessage, DecodeError> {
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0;
    let mut message = None;
    let mut in_user_list = false;
    let mut current = None;
    let mut name_depth = None;
    loop {
        let invalid = DecodeError::Xml(reader.buffer_position());
        match reader
            .read_event()
            .map_err(|_| DecodeError::Xml(reader.error_position()))?
        {
            Event::Start(tag) => {
                depth += 1;
                let attribute =
                    |key| attr(&tag, key).map_err(|_| DecodeError::Xml(reader.buffer_position()));
                match (depth, tag.name().as_ref()) {
                    (1, b"msg") if message.is_none() => {}
                    (1, _) => return Err(invalid),
                    (2, b"body") if message.is_none() => {
                        let action = attribute("action")?
                            .filter(|s| !s.is_empty())
                            .ok_or(invalid)?;
                        let room = attribute("r")?
                            .map(|s| s.parse().map(AreaId))
                            .transpose()
                            .map_err(|_| DecodeError::Xml(reader.buffer_position()))?;
                        message = Some(XmlMessage {
                            action,
                            room,
                            users: vec![],
                            error: None,
                        });
                    }
                    (2, _) => return Err(invalid),
                    (3, b"uLs") => in_user_list = true,
                    (3, b"u" | b"user") | (4, b"u") if depth == 3 || in_user_list => {
                        let key = if tag.name().as_ref() == b"u" {
                            "i"
                        } else {
                            "id"
                        };
                        current =
                            attribute(key)?
                                .and_then(|id| id.parse().ok())
                                .map(|id| XmlUser {
                                    id: EntityId(id),
                                    name: None,
                                });
                    }
                    (_, b"n") if current.is_some() => name_depth = Some(depth),
                    (_, b"error") => {
                        if let Some(msg) = &mut message {
                            msg.error = attribute("msg")?;
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) => {
                let text = t.unescape().map_err(|_| invalid)?;
                if name_depth.is_some()
                    && let Some(user) = &mut current
                {
                    user.name.get_or_insert_default().push_str(&text);
                } else if depth == 0 && !text.trim().is_empty() {
                    return Err(DecodeError::Xml(reader.buffer_position()));
                }
            }
            Event::CData(t) if name_depth.is_some() => {
                if let Some(user) = &mut current {
                    user.name
                        .get_or_insert_default()
                        .push_str(&t.decode().map_err(|_| invalid)?);
                }
            }
            Event::End(tag) => {
                if depth == 3 {
                    in_user_list = false;
                }
                if name_depth == Some(depth) {
                    name_depth = None;
                }
                if matches!(tag.name().as_ref(), b"u" | b"user")
                    && let (Some(user), Some(msg)) = (current.take(), &mut message)
                {
                    msg.users.push(user);
                }
                depth -= 1;
            }
            Event::Eof if depth == 0 => return message.ok_or(invalid),
            Event::CData(_) if depth == 0 => return Err(invalid),
            Event::Eof | Event::DocType(_) => return Err(invalid),
            _ => {}
        }
    }
}
