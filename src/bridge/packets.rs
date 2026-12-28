use std::{
    any::Any,
    cell::{Cell, OnceCell},
    marker::PhantomData,
    rc::Rc,
    time::Duration,
};

pub(crate) use mira_protocol::fields as wire;
pub(crate) use mira_protocol::packet::{Format, Packet};
use mira_protocol::{MonMapId, diagnostic, packet::combat::CtPacket};
use serde::Deserialize;
use tokio::time::{Instant, timeout_at};

use super::{Event, Lagged, Subscription, Value, decode::Decode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interruption {
    Lagged,
    Disconnected,
}

pub(crate) fn disconnected(event: &Event) -> bool {
    matches!(event, Event::Connection { status } if status == "OnConnectionLost")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Sender {
    Client,
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Raw<'a> {
    pub(crate) from: Sender,
    pub(crate) text: &'a str,
}

pub(crate) fn raw(event: &Event) -> Option<Raw<'_>> {
    let Event::SmartFoxDebug { line } = event else {
        return None;
    };
    read_line(line)
}

fn read_line(line: &str) -> Option<Raw<'_>> {
    const SENT: [&str; 3] = ["[Sending - STR]: ", "[Sending - JSON]: ", "[Sending]: "];
    const RECEIVED: &str = "[ RECEIVED ]: ";
    let line = line.trim();
    let (from, text) = match line.strip_prefix(RECEIVED) {
        Some(text) => (Sender::Server, text),
        None => (
            Sender::Client,
            SENT.iter().find_map(|prefix| line.strip_prefix(prefix))?,
        ),
    };
    let text = without_length(text).trim();
    (!text.is_empty()).then_some(Raw { from, text })
}

fn without_length(text: &str) -> &str {
    text.rsplit_once(", (len: ")
        .filter(|(_, length)| {
            length.strip_suffix(')').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            })
        })
        .map_or(text, |(text, _)| text)
}

#[derive(Debug, Clone)]
pub(crate) struct Response(Rc<ResponseData>);

#[derive(Debug)]
struct ResponseData {
    format: Option<Format>,
    command: Option<String>,
    text: OnceCell<String>,
    body: OnceCell<Option<serde_json::Value>>,
    decoded: OnceCell<Option<Rc<dyn Any>>>,
    monster_deaths: OnceCell<Box<[MonMapId]>>,
    identity: OnceCell<Rc<SessionIdentity>>,
    username_failed: Cell<bool>,
    user_id_failed: Cell<bool>,
}

#[derive(Debug, Default)]
pub(crate) struct SessionIdentity {
    retired: Cell<bool>,
    username: OnceCell<String>,
    user_id: OnceCell<i32>,
}

impl SessionIdentity {
    pub(crate) fn identify(&self, id: i32, name: &str) {
        self.user_id.get_or_init(|| id);
        self.username.get_or_init(|| name.to_owned());
    }

    pub(crate) fn retire(&self) {
        self.retired.set(true);
    }

    fn read<'a, T>(
        &self,
        cached: &'a OnceCell<T>,
        failed: &Cell<bool>,
        read: impl FnOnce() -> Option<T>,
    ) -> Option<&'a T> {
        if let Some(value) = cached.get() {
            return Some(value);
        }
        if self.retired.get() || failed.get() {
            return None;
        }
        let Some(value) = read() else {
            failed.set(true);
            return None;
        };
        Some(cached.get_or_init(|| value))
    }
}

impl PartialEq for Response {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
            || (self.0.format, &self.0.command, self.text())
                == (other.0.format, &other.0.command, other.text())
    }
}

impl Response {
    fn new(format: Option<Format>, command: Option<String>, text: String) -> Self {
        if format.is_none() || command.as_deref().is_none_or(str::is_empty) {
            diagnostic::text("missing extension format or command", &text);
        }
        Self(Rc::new(ResponseData {
            format,
            command,
            text: OnceCell::from(text),
            body: OnceCell::new(),
            decoded: OnceCell::new(),
            monster_deaths: OnceCell::new(),
            identity: OnceCell::new(),
            username_failed: Cell::new(false),
            user_id_failed: Cell::new(false),
        }))
    }

    pub(crate) fn set_identity(&self, identity: Rc<SessionIdentity>) {
        self.0.identity.set(identity).unwrap();
    }

    pub(crate) fn set_monster_deaths(&self, ids: &[MonMapId]) {
        let mut deaths: Box<[MonMapId]> = ids.into();
        deaths.sort_unstable();
        self.0.monster_deaths.set(deaths).unwrap();
    }

    pub(crate) fn may_report_deaths(&self) -> bool {
        self.0
            .monster_deaths
            .get()
            .map_or_else(|| self.is::<CtPacket>(), |deaths| !deaths.is_empty())
    }

    pub(crate) fn monster_deaths(&self) -> &[MonMapId] {
        // Flash can receive combat packets before we have a room snapshot.
        self.0.monster_deaths.get_or_init(|| {
            self.read::<CtPacket>()
                .map(|fight| fight.deaths().into_boxed_slice())
                .unwrap_or_default()
        })
    }

    pub(crate) fn username(&self, read: impl FnOnce() -> Option<String>) -> Option<&str> {
        let identity = self.0.identity.get_or_init(Rc::default);
        identity
            .read(&identity.username, &self.0.username_failed, read)
            .map(String::as_str)
    }

    pub(crate) fn user_id(&self, read: impl FnOnce() -> Option<i32>) -> Option<i32> {
        let identity = self.0.identity.get_or_init(Rc::default);
        identity
            .read(&identity.user_id, &self.0.user_id_failed, read)
            .copied()
    }

    pub(crate) fn native(format: Format, command: String, body: serde_json::Value) -> Self {
        Self(Rc::new(ResponseData {
            format: Some(format),
            command: Some(command),
            text: OnceCell::new(),
            body: OnceCell::from(Some(body)),
            decoded: OnceCell::new(),
            monster_deaths: OnceCell::new(),
            identity: OnceCell::new(),
            username_failed: Cell::new(false),
            user_id_failed: Cell::new(false),
        }))
    }

    pub(crate) fn body(&self) -> Option<&serde_json::Value> {
        #[derive(Deserialize)]
        struct Envelope {
            #[serde(rename = "dataObj")]
            data: serde_json::Value,
        }
        self.0
            .body
            .get_or_init(|| {
                let text = self.0.text.get()?;
                let expected = self.command()?;
                let data = match serde_json::from_str::<Envelope>(text) {
                    Ok(envelope) => envelope.data,
                    Err(error) => {
                        diagnostic::text(
                            format_args!(
                                "invalid extension envelope at {}:{}",
                                error.line(),
                                error.column()
                            ),
                            text,
                        );
                        return None;
                    }
                };
                let command = match self.0.format? {
                    Format::Json => data.get("cmd"),
                    Format::Str => data.get(0),
                };
                if command.and_then(serde_json::Value::as_str) != Some(expected) {
                    diagnostic::text("extension command doesn't match body", text);
                    return None;
                }
                Some(data)
            })
            .as_ref()
    }

    pub(crate) fn text(&self) -> &str {
        self.0.text.get_or_init(|| {
            #[derive(serde::Serialize)]
            struct Envelope<'a> {
                #[serde(rename = "type")]
                kind: &'static str,
                #[serde(rename = "dataObj")]
                data: &'a serde_json::Value,
            }
            let kind = if self.0.format == Some(Format::Json) {
                "json"
            } else {
                "str"
            };
            serde_json::to_string(&Envelope {
                kind,
                data: self.body().expect("a native response has a body"),
            })
            .unwrap()
        })
    }

    pub(crate) fn command(&self) -> Option<&str> {
        self.0.format.and(self.0.command.as_deref())
    }

    pub(crate) fn matches(&self, format: Format, cmd: &str) -> bool {
        self.0.format == Some(format) && self.0.command.as_deref() == Some(cmd)
    }

    pub(crate) fn is<T: Packet>(&self) -> bool {
        self.matches(T::FORMAT, T::CMD)
    }

    pub(crate) fn read<T: Packet>(&self) -> Option<Rc<T>> {
        if !self.is::<T>() {
            return None;
        }

        let decoded = self.0.decoded.get_or_init(|| {
            let body = self.body()?;
            match T::deserialize(body) {
                Ok(packet) => Some(Rc::new(packet) as Rc<dyn Any>),
                Err(_) => {
                    report_invalid_packet::<T>(body);
                    None
                }
            }
        });
        decoded.as_ref().map(|packet| {
            packet.clone().downcast::<T>().unwrap_or_else(|_| {
                panic!(
                    "more than one packet type declared for {:?} {}",
                    T::FORMAT,
                    T::CMD
                )
            })
        })
    }
}

fn report_invalid_packet<T: Packet>(body: &serde_json::Value) {
    use serde_path_to_error::Segment;
    use std::fmt::Write as _;

    if !tracing::enabled!(target: "mira::packets", tracing::Level::DEBUG) {
        return;
    }
    let Err(error) = serde_path_to_error::deserialize::<_, T>(body) else {
        return;
    };
    let mut path = String::new();
    let mut value = body;
    let mut keyed = false;
    for segment in error.path() {
        if path.len() >= 96 {
            path.push_str("...");
            break;
        }
        match segment {
            Segment::Seq { index } => {
                write!(path, "[{index}]").unwrap();
                keyed = false;
                value = &value[*index];
            }
            Segment::Map { key } if key.len() <= 96 => {
                if !path.is_empty() {
                    path.push('.');
                }
                let field = if keyed {
                    "?"
                } else {
                    diagnostic::field_name(key)
                };
                path.push_str(field);
                keyed = matches!(field, "p" | "m" | "items" | "quests");
                value = &value[key];
            }
            _ => {
                path.push_str("...");
                break;
            }
        }
    }
    if path.is_empty() {
        diagnostic::body(T::CMD, "invalid packet field", body);
    } else {
        diagnostic::body(T::CMD, format_args!("invalid field {path}"), value);
    }
}

impl Decode for Response {
    const EXPECTED: &'static str = "an extension response format, command and payload";

    fn decode(value: Value) -> Result<Self, Value> {
        let Value::List(parts) = value else {
            return Err(value);
        };
        match <[Value; 3]>::try_from(parts) {
            Ok(
                [
                    Value::String(format),
                    Value::String(command),
                    Value::String(text),
                ],
            ) => Ok(Self::new(Format::read(&format), Some(command), text)),
            Ok([Value::String(format), Value::Null, Value::String(text)]) => {
                Ok(Self::new(Format::read(&format), None, text))
            }
            Ok(parts) => Err(Value::List(parts.into())),
            Err(parts) => Err(Value::List(parts)),
        }
    }
}

#[cfg(test)]
impl From<String> for Response {
    fn from(text: String) -> Self {
        let envelope: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let format = envelope["type"].as_str().and_then(Format::read);
        let body = &envelope["dataObj"];
        let command = match format {
            Some(Format::Json) => body["cmd"].as_str(),
            Some(Format::Str) => body[0].as_str(),
            None => None,
        };
        Self::new(format, command.map(str::to_owned), text)
    }
}

#[cfg(test)]
impl From<&str> for Response {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

pub(crate) struct Packets<T> {
    events: Subscription,
    packet: PhantomData<fn() -> T>,
}

impl<T: Packet> Packets<T> {
    pub(crate) fn subscribe(subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription) -> Self {
        Self {
            events: subscribe(Self::wants),
            packet: PhantomData,
        }
    }

    pub(crate) fn wants(event: &Event) -> bool {
        let Event::ExtensionResponse { packet } = event else {
            return disconnected(event);
        };
        packet.is::<T>()
    }

    pub(crate) async fn next(&self) -> Result<Rc<T>, Interruption> {
        loop {
            let event = self
                .events
                .next()
                .await
                .map_err(|Lagged| Interruption::Lagged)?;
            let Event::ExtensionResponse { packet } = event else {
                return Err(Interruption::Disconnected);
            };
            if let Some(decoded) = packet.read() {
                return Ok(decoded);
            }
        }
    }

    pub(crate) async fn answer<R>(
        &self,
        within: Duration,
        mut answer: impl FnMut(&T) -> Option<R>,
    ) -> Option<R> {
        let deadline = Instant::now() + within;
        loop {
            match timeout_at(deadline, self.next()).await {
                Ok(Ok(packet)) => {
                    if let Some(result) = answer(&packet) {
                        return Some(result);
                    }
                }
                Ok(Err(Interruption::Lagged)) => {}
                Ok(Err(Interruption::Disconnected)) | Err(_) => return None,
            }
        }
    }

    pub(crate) fn clear(&self) {
        self.events.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Events;

    #[test]
    fn whole_rejects_fractions_and_saturating_casts() {
        let min = i64::MIN as f64;
        let end = i64::MAX as f64;
        assert_eq!(wire::whole(min), Some(i64::MIN));
        assert_eq!(wire::whole(end.next_down()), Some(i64::MAX - 1023));
        assert_eq!(wire::whole::<i64>(-0.0), Some(0));
        for number in [
            min.next_down(),
            end,
            1e30,
            -1e30,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1.5,
            -0.25,
        ] {
            assert_eq!(wire::whole::<i64>(number), None, "{number}");
        }
        assert_eq!(wire::whole::<u8>(256.0), None);
    }

    #[derive(Debug, PartialEq, Deserialize)]
    struct WavePacket {
        size: u32,
    }

    impl Packet for WavePacket {
        const FORMAT: Format = Format::Json;
        const CMD: &'static str = "wave";
    }

    #[derive(Debug, PartialEq, Deserialize)]
    struct RespawnMonPacket {
        cmd: String,
        room: String,
        ids: String,
    }

    impl Packet for RespawnMonPacket {
        const FORMAT: Format = Format::Str;
        const CMD: &'static str = "respawnMon";
    }

    #[test]
    fn smartfox_debug_lines_read_as_the_packet_each_side_sent() {
        let read = |line: &str| {
            raw(&Event::SmartFoxDebug { line: line.into() })
                .map(|raw| (raw.from, raw.text.to_owned()))
        };
        assert_eq!(
            read("[Sending - STR]: %xt%zm%afk%1%true%, (len: 24)\n"),
            Some((Sender::Client, "%xt%zm%afk%1%true%".into()))
        );
        let check = mira_protocol::wire::encode::VERSION_CHECK;
        assert_eq!(
            read(&format!("[Sending]: {check}\n")),
            Some((Sender::Client, check.into()))
        );
        assert_eq!(
            read(r#"[Sending - JSON]: {"t":"sys","b":{"o":{"cmd":"joinOK"}}}"#),
            Some((
                Sender::Client,
                r#"{"t":"sys","b":{"o":{"cmd":"joinOK"}}}"#.into()
            ))
        );
        assert_eq!(
            read("[ RECEIVED ]: %xt%server%-1%Welcome, (len: 1)%, (len: 32)"),
            Some((Sender::Server, "%xt%server%-1%Welcome, (len: 1)%".into()))
        );
        assert_eq!(
            read("[ RECEIVED ]: %xt%chatm%-1%zone~hi, (len: x)%"),
            Some((Sender::Server, "%xt%chatm%-1%zone~hi, (len: x)%".into()))
        );
        assert_eq!(read("Connection lost"), None);
        assert_eq!(read("[ RECEIVED ]: , (len: 0)"), None);
    }

    fn publish(events: &Events, packets: &[&str]) {
        for packet in packets {
            events.publish(&Event::ExtensionResponse {
                packet: (*packet).into(),
            });
        }
    }

    #[tokio::test]
    async fn only_well_formed_json_packets_with_that_cmd_arrive() {
        let events = Events::default();
        let waves = Packets::<WavePacket>::subscribe(|wants| events.subscribe(wants));
        publish(
            &events,
            &[
                r#"{"type":"json","dataObj":{"cmd":"waves","size":1}}"#,
                r#"{"type":"json","dataObj":{"cmd":"ct","nested":{"cmd":"wave"},"size":2}}"#,
                r#"{"type":"str","dataObj":["wave",3]}"#,
                r#"{"type":"json","dataObj":{"cmd":"wave","size":"four"}}"#,
                r#"{"type":"json","dataObj":{"size":5,"cmd":"wave"}}"#,
            ],
        );
        assert_eq!(waves.next().await.as_deref(), Ok(&WavePacket { size: 5 }));
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_connection_ends_the_wait_at_once() {
        let events = Events::default();
        let waves = Packets::<WavePacket>::subscribe(|wants| events.subscribe(wants));
        let connection = |status: &str| Event::Connection {
            status: status.into(),
        };
        events.publish(&connection("OnConnection"));
        publish(
            &events,
            &[r#"{"type":"json","dataObj":{"cmd":"wave","size":1}}"#],
        );
        events.publish(&connection("OnConnectionLost"));
        publish(
            &events,
            &[r#"{"type":"json","dataObj":{"cmd":"wave","size":2}}"#],
        );
        let started = tokio::time::Instant::now();
        let answer = waves
            .answer(Duration::from_secs(5), |wave| {
                (wave.size == 2).then_some(())
            })
            .await;
        assert_eq!(answer, None);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[test]
    fn ids_read_whole_numbers_and_numeric_strings() {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(rename = "ItemID", default, deserialize_with = "wire::integer")]
            item_id: Option<i32>,
        }
        let read = |id: serde_json::Value| {
            serde_json::from_value::<Reply>(serde_json::json!({ "ItemID": id }))
                .unwrap()
                .item_id
        };
        assert_eq!(read(serde_json::json!(5)), Some(5));
        assert_eq!(read(serde_json::json!(5.0)), Some(5));
        assert_eq!(read(serde_json::json!(" 5 ")), Some(5));
        assert_eq!(read(serde_json::json!(5.5)), None);
        assert_eq!(read(serde_json::json!(3_000_000_000_u64)), None);
        assert_eq!(read(serde_json::json!("five")), None);
    }

    #[tokio::test]
    async fn str_packets_read_their_fields_by_position() {
        let events = Events::default();
        let respawns = Packets::<RespawnMonPacket>::subscribe(|wants| events.subscribe(wants));
        publish(
            &events,
            &[
                r#"{"type":"json","dataObj":{"cmd":"respawnMon","room":"-1","ids":"1"}}"#,
                r#"{"type":"str","dataObj":["respawnMon","-1","2,3"]}"#,
            ],
        );
        assert_eq!(
            respawns.next().await.as_deref(),
            Ok(&RespawnMonPacket {
                cmd: "respawnMon".into(),
                room: "-1".into(),
                ids: "2,3".into(),
            })
        );
    }
}
