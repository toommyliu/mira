use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Moves(watch::Sender<usize>);

#[must_use]
pub(crate) struct Moving<'a>(&'a Moves);

impl Moves {
    pub(crate) fn begin(&self) -> Moving<'_> {
        self.0.send_modify(|count| *count += 1);
        Moving(self)
    }
}

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.0.0.send_modify(|count| *count -= 1);
    }
}
