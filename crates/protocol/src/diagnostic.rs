//! Read failures use the regular debug log. The optional packet inspector
//! still gets the original incoming text, in wire order.
use std::fmt;

use serde_json::Value;

// Keep one bad inventory or map from filling the log.
const LIMIT: usize = 2_000;

fn excerpt(text: &str) -> &str {
    let text = &text[..text.floor_char_boundary(LIMIT)];
    let lower = text.to_ascii_lowercase();
    if !text.starts_with(['{', '[', '%'])
        || [
            "login",
            "password",
            "strpass",
            "spass",
            "\"pass\"",
            "pass=",
            "token",
            "strip",
            "email",
            "mailbody",
            "mailmessage",
            "smsg",
            "sessionkey",
            "chat",
            "%pm%",
            "whisper",
            "authorization",
            "\"msg\"",
            "\"message\"",
            "\\u",
        ]
        .iter()
        .any(|key| lower.contains(key))
    {
        return "<redacted>";
    }
    text
}

pub fn text(reason: impl fmt::Display, packet: &str) {
    tracing::debug!(target: "mira::packets", %reason, bytes = packet.len(), clipped = packet.len() > LIMIT,
        packet = ?excerpt(packet), "unreadable game packet");
}

pub fn body(command: &str, reason: impl fmt::Display, packet: &Value) {
    if !tracing::enabled!(target: "mira::packets", tracing::Level::DEBUG) {
        return;
    }
    let mut buffer = [0; LIMIT];
    let mut remaining = &mut buffer[..];
    let clipped = serde_json::to_writer(&mut remaining, packet).is_err();
    let len = LIMIT - remaining.len();
    let text = String::from_utf8_lossy(&buffer[..len]);
    tracing::debug!(target: "mira::packets", command, %reason, clipped,
        packet = ?excerpt(&text), "unreadable game packet");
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
