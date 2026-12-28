//! Read failures use the regular debug log. The optional packet inspector
//! still gets the original incoming text, in wire order.
use std::fmt;

use serde_json::Value;

use crate::wire::DecodeError;

// Even object keys can be player names. Look up fixed schema fields only.
const FIELDS: &[&str] = &[
    "uid",
    "data",
    "areaId",
    "monBranch",
    "MonMapID",
    "MonID",
    "items",
    "hitems",
    "titems",
    "ItemID",
    "ItemIDs",
    "iQty",
    "quests",
    "QuestID",
    "shopinfo",
    "ShopID",
    "ShopItemID",
    "turnin",
    "count",
    "success",
    "args",
    "zoneSet",
    "o",
    "a",
    "m",
    "p",
    "strFrame",
    "strPad",
    "intState",
    "intHP",
    "intMP",
];

pub fn field_name(key: &str) -> &'static str {
    FIELDS
        .iter()
        .copied()
        .find(|&name| name == key)
        .unwrap_or("?")
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

struct Schema<'a>(&'a Value);

impl fmt::Display for Schema<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Value::Object(fields) => {
                write!(f, "object({})", fields.len())?;
                for &name in FIELDS {
                    if let Some(value) = fields.get(name) {
                        write!(f, " {name}:{}", kind(value))?;
                    }
                }
            }
            Value::Array(values) => {
                write!(f, "array({})", values.len())?;
                for (index, value) in values.iter().take(8).enumerate() {
                    write!(f, " [{index}]:{}", kind(value))?;
                }
            }
            value => f.write_str(kind(value))?,
        }
        Ok(())
    }
}

pub fn text(reason: impl fmt::Display, packet: &str) {
    let format = match packet.as_bytes().first() {
        Some(b'{' | b'[') => "json",
        Some(b'%') => "xt",
        Some(b'<') => "xml",
        _ => "unknown",
    };
    tracing::debug!(target: "mira::packets", %reason, format, bytes = packet.len(),
        "unreadable game packet");
}

pub fn decode(error: &DecodeError, packet: &str) {
    match error {
        DecodeError::UnknownKind(first) => {
            let kind = match first {
                c if c.is_ascii_whitespace() => "whitespace",
                c if c.is_ascii_control() => "control character",
                c if c.is_ascii_alphanumeric() => "ASCII letter or digit",
                c if c.is_ascii() => "punctuation",
                _ => "non-ASCII",
            };
            text(
                format_args!("unknown message kind at byte 0 ({kind})"),
                packet,
            );
        }
        DecodeError::Xml(_) => text("malformed XML", packet),
        DecodeError::Json(error) => text(
            format_args!(
                "malformed JSON ({:?}) at {}:{}",
                error.classify(),
                error.line(),
                error.column()
            ),
            packet,
        ),
        DecodeError::Empty
        | DecodeError::Base64(_)
        | DecodeError::Inflate(_)
        | DecodeError::TooLarge
        | DecodeError::Utf8(_)
        | DecodeError::NoAction
        | DecodeError::NoCmd
        | DecodeError::MalformedXt => text(error, packet),
    }
}

pub fn body(command: &'static str, reason: impl fmt::Display, packet: &Value) {
    tracing::debug!(target: "mira::packets", command, %reason, schema = %Schema(packet),
        "unreadable game packet");
}

/// Sample the first bad row, even if an entire list was unreadable.
pub(crate) struct RowErrors {
    command: &'static str,
    rejected: usize,
}

impl RowErrors {
    pub(crate) fn new(command: &'static str) -> Self {
        Self {
            command,
            rejected: 0,
        }
    }

    pub(crate) fn record(&mut self, reason: impl fmt::Display, row: &Value) {
        self.rejected += 1;
        if self.rejected == 1 {
            body(self.command, reason, row);
        }
    }
}

impl Drop for RowErrors {
    fn drop(&mut self) {
        if self.rejected > 1 {
            tracing::debug!(target: "mira::packets", command = self.command,
                rejected = self.rejected, "skipped invalid game rows");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn invalid_player_rows_show_field_types_without_character_data() {
        let row = json!({
            "uid": "fake-id",
            "data": {
                "strUsername": "SyntheticPlayer",
                "CharID": 765432101,
                "guild": {"Name": "SyntheticGuild"},
            },
        });
        let sample = Schema(&row).to_string();
        for private in ["SyntheticPlayer", "765432101", "SyntheticGuild", "fake-id"] {
            assert!(!sample.contains(private), "{sample}");
        }
        assert!(
            sample.contains("uid:string") && sample.contains("data:object"),
            "{sample}"
        );
    }

    #[test]
    fn samples_exclude_dynamic_keys_and_values_even_in_known_fields() {
        let packet = json!({
            "PrivatePlayer": {"sToken":"private-token"},
            "ItemID": "private-text",
            "iQty": 987654321,
            "items": [{"uid":"private-id"}],
            "sMsg": "private-message",
        });
        let sample = Schema(&packet).to_string();
        assert!(
            sample.contains("ItemID:string") && sample.contains("iQty:number"),
            "{sample}"
        );
        assert!(sample.contains("items:array"), "{sample}");
        for private in ["PrivatePlayer", "private-", "987654321"] {
            assert!(!sample.contains(private), "{sample}");
        }
    }

    #[test]
    fn long_positional_packets_have_bounded_type_samples() {
        let values = Value::Array(vec![json!("private-text"); 4_000]);
        let sample = Schema(&values).to_string();
        assert!(
            sample.contains("array(4000)") && sample.contains("[0]:string"),
            "{sample}"
        );
        assert!(
            !sample.contains("private-text") && sample.len() < 200,
            "{sample}"
        );
    }
}
