use super::MAX_MESSAGE_BYTES;

pub fn frame(text: &str) -> std::io::Result<Vec<u8>> {
    if text.is_empty() || text.len() > MAX_MESSAGE_BYTES || text.contains('\0') {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::with_capacity(text.len() + 1);
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
    Ok(bytes)
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("a game message exceeds {MAX_MESSAGE_BYTES} bytes")]
pub struct FrameTooLong;

#[derive(Default)]
pub struct Framer {
    partial: Vec<u8>,
}

impl Framer {
    pub fn push(
        &mut self,
        bytes: &[u8],
        mut receive: impl FnMut(&[u8]),
    ) -> Result<(), FrameTooLong> {
        let mut remaining = bytes;
        while !remaining.is_empty() {
            let len = remaining
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(remaining.len());
            if len > MAX_MESSAGE_BYTES - self.partial.len() {
                self.partial.clear();
                return Err(FrameTooLong);
            }
            let (chunk, rest) = remaining.split_at(len);
            if rest.is_empty() {
                self.partial.extend_from_slice(chunk);
                break;
            }
            if !self.partial.is_empty() {
                self.partial.extend_from_slice(chunk);
                receive(&self.partial);
                self.partial.clear();
            } else if !chunk.is_empty() {
                receive(chunk);
            }
            remaining = &rest[1..];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_write_must_be_one_nonempty_message() {
        assert!(frame("").is_err());
        assert!(frame("one\0two").is_err());
        assert_eq!(frame("one").unwrap(), b"one\0");
    }

    #[test]
    fn arbitrary_chunks_and_empty_frames_preserve_order() {
        let mut framer = Framer::default();
        let mut frames = Vec::new();
        for chunk in [b"%xt%hi%-1%\0%xt%serv".as_slice(), b"er%-1%ok%\0\0two\0"] {
            framer
                .push(chunk, |frame| {
                    frames.push(String::from_utf8(frame.to_vec()).unwrap())
                })
                .unwrap();
        }
        assert_eq!(frames, ["%xt%hi%-1%", "%xt%server%-1%ok%", "two"]);
    }

    #[test]
    fn terminators_do_not_bypass_the_frame_limit() {
        let mut framer = Framer::default();
        framer
            .push(&vec![1; MAX_MESSAGE_BYTES], |_| panic!())
            .unwrap();
        assert_eq!(framer.push(b"x\0", |_| panic!()), Err(FrameTooLong));
    }
}
