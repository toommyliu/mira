use std::{borrow::Cow, io::Read, str};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use flate2::read::{DeflateDecoder, ZlibDecoder};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use serde::Deserialize;
use serde_json::value::RawValue;

pub const MAX_FRAME: usize = 16 << 20;

// Errors may be logged. Neither error messages from parsers nor frame excerpts are
// safe here, since even a malformed frame can contain a chat line or a login.
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    #[error("frame exceeds the size limit")]
    TooLarge,
    #[error("invalid compressed frame")]
    Compressed,
    #[error("invalid text frame")]
    Text,
    #[error("invalid system message")]
    Xml,
    #[error("invalid extension data")]
    Json,
    #[error("invalid extension fields")]
    Xt,
    #[error("unexpected packet format")]
    Format,
}

#[derive(Default)]
pub struct Framer {
    partial: Vec<u8>,
    complete: bool,
}

impl Framer {
    /// Borrow contiguous frames directly from the read buffer. A frame spanning
    /// two reads stays in the scratch buffer until the caller consumes it.
    pub fn next<'a, 'b: 'a>(&'a mut self, bytes: &mut &'b [u8]) -> Result<Option<&'a [u8]>, Error> {
        if self.complete {
            self.partial.clear();
            self.complete = false;
        }
        if self.partial.is_empty() {
            while let Some(rest) = bytes.strip_prefix(&[0]) {
                *bytes = rest;
            }
        }
        let end = bytes.iter().position(|b| *b == 0);
        let n = end.unwrap_or(bytes.len());
        if n > MAX_FRAME - self.partial.len() {
            return Err(Error::TooLarge);
        }
        let (part, rest) = bytes.split_at(n);
        *bytes = rest.get(1..).unwrap_or_default();
        if self.partial.is_empty() && end.is_some() {
            return Ok(Some(part));
        }
        self.partial.extend_from_slice(part);
        self.complete = end.is_some();
        Ok(self.complete.then_some(&self.partial))
    }
}

pub fn unpack(frame: &[u8]) -> Result<Cow<'_, str>, Error> {
    if frame.len() > MAX_FRAME {
        return Err(Error::TooLarge);
    }
    let Some(payload) = frame.strip_prefix(b"Z") else {
        return str::from_utf8(frame)
            .map(Cow::Borrowed)
            .map_err(|_| Error::Text);
    };
    let engine = if payload.len().is_multiple_of(4) {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    let compressed = engine.decode(payload).map_err(|_| Error::Compressed)?;
    let mut out = Vec::new();
    let limit = MAX_FRAME as u64 + 1;
    if ZlibDecoder::new(&compressed[..])
        .take(limit)
        .read_to_end(&mut out)
        .is_err()
    {
        out.clear();
        DeflateDecoder::new(&compressed[..])
            .take(limit)
            .read_to_end(&mut out)
            .map_err(|_| Error::Compressed)?;
    }
    if out.len() > MAX_FRAME {
        return Err(Error::TooLarge);
    }
    String::from_utf8(out)
        .map(Cow::Owned)
        .map_err(|_| Error::Text)
}

pub enum Packet<'a> {
    System(System),
    Xt(Xt<'a>),
    Json { cmd: &'a str, data: &'a RawValue },
}

pub struct System {
    pub action: String,
    pub user: Option<i32>,
    pub name: String,
}

#[derive(Clone, Copy)]
pub struct Xt<'a> {
    pub cmd: &'a str,
    pub room: &'a str,
    args: &'a str,
}

impl<'a> Xt<'a> {
    pub fn args(self) -> impl Iterator<Item = &'a str> {
        self.args.split_terminator('%')
    }

    pub fn arg(self, i: usize) -> Option<&'a str> {
        self.args().nth(i)
    }
}

pub fn parse(text: &str) -> Result<Packet<'_>, Error> {
    #[derive(Deserialize)]
    struct Envelope<'a> {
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
        cmd: &'a str,
    }

    if text.len() > MAX_FRAME {
        return Err(Error::TooLarge);
    }
    let text = text.trim_start();
    match text.as_bytes().first() {
        Some(b'<') => system(text).map(Packet::System),
        Some(b'{') => {
            let data = serde_json::from_str::<Envelope>(text)
                .map_err(|_| Error::Json)?
                .b
                .o;
            let Command { cmd } = serde_json::from_str(data.get()).map_err(|_| Error::Json)?;
            Ok(Packet::Json { cmd, data })
        }
        Some(b'%') => {
            let mut fields = text.strip_prefix("%xt%").ok_or(Error::Xt)?.splitn(3, '%');
            let cmd = fields.next().filter(|s| !s.is_empty()).ok_or(Error::Xt)?;
            let room = fields.next().ok_or(Error::Xt)?;
            Ok(Packet::Xt(Xt {
                cmd,
                room,
                args: fields.next().unwrap_or_default(),
            }))
        }
        _ => Err(Error::Format),
    }
}

fn attr(tag: &BytesStart<'_>, key: &str) -> Result<String, Error> {
    tag.try_get_attribute(key)
        .map_err(|_| Error::Xml)?
        .ok_or(Error::Xml)?
        .unescape_value()
        .map(Cow::into_owned)
        .map_err(|_| Error::Xml)
}

fn system(text: &str) -> Result<System, Error> {
    let mut reader = Reader::from_str(text);
    let mut action = None;
    let mut user = None;
    let mut name = String::new();
    let mut in_name = false;
    loop {
        match reader.read_event().map_err(|_| Error::Xml)? {
            Event::Start(tag) | Event::Empty(tag) => match tag.name().as_ref() {
                b"body" => action = Some(attr(&tag, "action")?),
                b"u" | b"user" if user.is_none() => {
                    let key = if tag.name().as_ref() == b"u" {
                        "i"
                    } else {
                        "id"
                    };
                    user = attr(&tag, key).ok().and_then(|id| id.parse().ok());
                }
                b"n" if user.is_some() && name.is_empty() => in_name = true,
                _ => {}
            },
            Event::End(tag) if tag.name().as_ref() == b"n" => in_name = false,
            Event::Text(t) if in_name => name.push_str(&t.unescape().map_err(|_| Error::Xml)?),
            Event::CData(t) if in_name => name.push_str(&t.decode().map_err(|_| Error::Xml)?),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(System {
        action: action.ok_or(Error::Xml)?,
        user,
        name,
    })
}

pub fn xt(cmd: &str, room: i32, args: &[&str]) -> Result<String, Error> {
    if cmd.len() > MAX_FRAME - 32 {
        return Err(Error::TooLarge);
    }
    if cmd.is_empty()
        || std::iter::once(cmd)
            .chain(args.iter().copied())
            .any(|v| v.contains(['%', '\0']))
    {
        return Err(Error::Xt);
    }
    let mut out = format!("%xt%zm%{cmd}%{room}%");
    for arg in args {
        if arg.len() >= MAX_FRAME.saturating_sub(out.len()) {
            return Err(Error::TooLarge);
        }
        out.push_str(arg);
        out.push('%');
    }
    Ok(out)
}
