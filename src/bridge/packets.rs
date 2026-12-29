use std::{
    any::Any,
    cell::{Cell, OnceCell},
    marker::PhantomData,
    rc::Rc,
    time::Duration,
};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, IgnoredAny},
};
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
    if line.starts_with("%xt%") {
        return Some(Raw {
            from: Sender::Client,
            text: line,
        });
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Json,
    Str,
}

impl Format {
    fn read(format: &str) -> Option<Self> {
        match format {
            "json" => Some(Self::Json),
            "str" => Some(Self::Str),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Response(Rc<ResponseData>);

#[derive(Debug)]
struct ResponseData {
    format: Option<Format>,
    command: Option<String>,
    text: String,
    decoded: OnceCell<Option<Rc<dyn Any>>>,
    identity: OnceCell<Rc<SessionIdentity>>,
    username_failed: Cell<bool>,
    user_id_failed: Cell<bool>,
}

#[derive(Debug, Default)]
pub(super) struct SessionIdentity {
    retired: Cell<bool>,
    username: OnceCell<String>,
    user_id: OnceCell<i32>,
}

impl SessionIdentity {
    pub(super) fn retire(&self) {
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
            || (self.0.format, &self.0.command, &self.0.text)
                == (other.0.format, &other.0.command, &other.0.text)
    }
}

impl Response {
    pub(super) fn lite(
        packet: mira_protocol::wire::Packet<'_>,
        update: mira_protocol::Update,
    ) -> Option<Self> {
        use mira_protocol::{Update, wire};
        let (format, cmd, text) = match packet {
            wire::Packet::Json { cmd, data } => (
                Format::Json,
                cmd,
                format!(r#"{{"type":"json","dataObj":{}}}"#, data.get()),
            ),
            wire::Packet::Xt(xt) => {
                let fields = [xt.cmd, xt.room]
                    .into_iter()
                    .chain(xt.args())
                    .collect::<Vec<_>>();
                let body = serde_json::to_string(&fields).ok()?;
                (
                    Format::Str,
                    xt.cmd,
                    format!(r#"{{"type":"str","dataObj":{body}}}"#),
                )
            }
            wire::Packet::System(_) => return None,
        };
        let packet = Self::new(Some(format), Some(cmd.into()), text);
        let decoded: Rc<dyn Any> = match update {
            Update::Combat(ct) => Rc::new(ct),
            Update::Battle(cb) => Rc::new(cb),
            _ => return Some(packet),
        };
        packet.0.decoded.set(Some(decoded)).unwrap();
        Some(packet)
    }

    fn new(format: Option<Format>, command: Option<String>, text: String) -> Self {
        Self(Rc::new(ResponseData {
            format,
            command,
            text,
            decoded: OnceCell::new(),
            identity: OnceCell::new(),
            username_failed: Cell::new(false),
            user_id_failed: Cell::new(false),
        }))
    }

    pub(super) fn set_identity(&self, identity: Rc<SessionIdentity>) {
        self.0.identity.set(identity).unwrap();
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

    pub(crate) fn text(&self) -> &str {
        &self.0.text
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

        #[derive(Deserialize)]
        struct Envelope<T> {
            #[serde(rename = "dataObj")]
            data: T,
        }

        let decoded = self.0.decoded.get_or_init(|| {
            let data = match T::FORMAT {
                Format::Json => serde_json::from_str::<Envelope<T>>(self.text()).map(|p| p.data),
                Format::Str => {
                    serde_json::from_str::<Envelope<Fields<T>>>(self.text()).map(|p| p.data.0)
                }
            };
            match data {
                Ok(data) => Some(Rc::new(data) as Rc<dyn Any>),
                Err(error) => {
                    tracing::debug!(
                        cmd = T::CMD,
                        column = error.column(),
                        "skipped an unreadable packet"
                    );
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

// XT replies are positional. Later server versions can append fields.
struct Fields<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Fields<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Prefix<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Prefix<T> {
            type Value = Fields<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("XT fields")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let data = T::deserialize(serde::de::value::SeqAccessDeserializer::new(&mut seq))?;
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Fields(data))
            }
        }
        de.deserialize_seq(Prefix(PhantomData))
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

pub(crate) trait Packet: DeserializeOwned + 'static {
    const FORMAT: Format;
    const CMD: &'static str;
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

pub(crate) mod wire {
    use super::*;

    pub(crate) use mira_protocol::flex::{flag, integer, number, text, whole};

    pub(crate) fn keyed<
        'de,
        D: Deserializer<'de>,
        K: Deserialize<'de> + Default,
        T: Deserialize<'de>,
    >(
        input: D,
    ) -> Result<Vec<(K, T)>, D::Error> {
        struct Keyed<K, T>(PhantomData<(K, T)>);

        impl<'de, K: Deserialize<'de> + Default, T: Deserialize<'de>> serde::de::Visitor<'de>
            for Keyed<K, T>
        {
            type Value = Vec<(K, T)>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("an object or array")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = seq.next_element()? {
                    entries.push((K::default(), entry));
                }
                Ok(entries)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Vec<(K, T)>, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(entries)
            }
        }

        input.deserialize_any(Keyed(PhantomData))
    }

    pub(crate) fn values<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        input: D,
    ) -> Result<Vec<T>, D::Error> {
        Ok(keyed::<_, IgnoredAny, T>(input)?
            .into_iter()
            .map(|(_, value)| value)
            .collect())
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
        assert_eq!(
            read(
                "[Sending]: <msg t='sys'><body action='verChk' r='0'><ver v='157' /></body></msg>\n"
            ),
            Some((
                Sender::Client,
                "<msg t='sys'><body action='verChk' r='0'><ver v='157' /></body></msg>".into()
            ))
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
