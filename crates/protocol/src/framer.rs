use crate::MAX_FRAME_BYTES;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("wire frame exceeds {MAX_FRAME_BYTES} bytes")]
pub struct FrameTooLong;

#[derive(Default)]
pub struct Framer {
    tail: Vec<u8>,
}

impl Framer {
    pub fn push(
        &mut self,
        bytes: &[u8],
        mut on_frame: impl FnMut(&[u8]),
    ) -> Result<(), FrameTooLong> {
        for chunk in bytes.split_inclusive(|&b| b == 0) {
            let complete = chunk.ends_with(&[0]);
            let data = &chunk[..chunk.len() - usize::from(complete)];
            if data.len() > MAX_FRAME_BYTES - self.tail.len() {
                self.tail.clear();
                return Err(FrameTooLong);
            }

            if complete && self.tail.is_empty() {
                if !data.is_empty() {
                    on_frame(data);
                }
            } else {
                self.tail.extend_from_slice(data);
                if complete {
                    on_frame(&self.tail);
                    self.tail.clear();
                }
            }
        }
        Ok(())
    }
}
