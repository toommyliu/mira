use crate::MAX_MESSAGE_BYTES;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("message longer than {MAX_MESSAGE_BYTES} bytes")]
pub struct FrameTooLong;

#[derive(Default)]
pub struct Framer {
    partial: Vec<u8>,
    failed: bool,
}

impl Framer {
    pub fn push(
        &mut self,
        mut data: &[u8],
        mut on_frame: impl FnMut(&[u8]),
    ) -> Result<(), FrameTooLong> {
        if self.failed {
            return Err(FrameTooLong);
        }
        while let Some(end) = data.iter().position(|&b| b == 0) {
            let segment = &data[..end];
            data = &data[end + 1..];
            if self.partial.is_empty() {
                if segment.len() > MAX_MESSAGE_BYTES {
                    self.failed = true;
                    return Err(FrameTooLong);
                }
                if !segment.is_empty() {
                    on_frame(segment);
                }
            } else {
                if self.partial.len().saturating_add(segment.len()) > MAX_MESSAGE_BYTES {
                    self.partial.clear();
                    self.failed = true;
                    return Err(FrameTooLong);
                }
                self.partial.extend_from_slice(segment);
                on_frame(&self.partial);
                self.partial.clear();
            }
        }
        if self.partial.len().saturating_add(data.len()) > MAX_MESSAGE_BYTES {
            self.partial.clear();
            self.failed = true;
            return Err(FrameTooLong);
        }
        self.partial.extend_from_slice(data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(framer: &mut Framer, data: &[u8]) -> Result<Vec<String>, FrameTooLong> {
        let mut out = Vec::new();
        framer.push(data, |frame| {
            out.push(String::from_utf8(frame.to_vec()).unwrap());
        })?;
        Ok(out)
    }

    #[test]
    fn splits_on_nul_and_keeps_the_partial_tail() {
        let mut framer = Framer::default();
        assert_eq!(
            collect(&mut framer, b"%xt%hi%-1%\0%xt%serv").unwrap(),
            ["%xt%hi%-1%"]
        );
        assert_eq!(
            collect(&mut framer, b"er%-1%ok%\0\0").unwrap(),
            ["%xt%server%-1%ok%"]
        );
        assert!(collect(&mut framer, b"").unwrap().is_empty());
    }

    #[test]
    fn rejects_oversized_complete_and_partial_frames() {
        let mut complete = Framer::default();
        let mut too_big = vec![b'a'; MAX_MESSAGE_BYTES + 1];
        too_big.push(0);
        assert_eq!(collect(&mut complete, &too_big), Err(FrameTooLong));
        assert_eq!(collect(&mut complete, b"%xt%ok%-1%\0"), Err(FrameTooLong));

        let mut partial = Framer::default();
        let half = vec![b'b'; MAX_MESSAGE_BYTES / 2 + 1];
        assert!(collect(&mut partial, &half).unwrap().is_empty());
        assert_eq!(collect(&mut partial, &half), Err(FrameTooLong));
        assert_eq!(collect(&mut partial, b"tail\0"), Err(FrameTooLong));
    }

    #[test]
    fn accepts_frame_at_exact_limit() {
        let mut framer = Framer::default();
        let exact = vec![b'x'; MAX_MESSAGE_BYTES];
        let mut seen = 0;
        framer.push(&exact, |_| seen += 1).unwrap();
        assert_eq!(seen, 0);
        framer.push(b"\0", |frame| seen = frame.len()).unwrap();
        assert_eq!(seen, MAX_MESSAGE_BYTES);
    }
}
