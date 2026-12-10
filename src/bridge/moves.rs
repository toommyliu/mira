use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Moves(watch::Sender<usize>);

#[must_use]
pub(crate) struct Moving<'a>(&'a Moves);

pub(crate) struct Calm(watch::Receiver<usize>);

impl Moves {
    pub(crate) fn begin(&self) -> Moving<'_> {
        self.0.send_modify(|count| *count += 1);
        Moving(self)
    }

    pub(crate) fn moving(&self) -> bool {
        *self.0.borrow() > 0
    }

    pub(crate) fn calm_now(&self) -> Option<Calm> {
        let moves = self.0.subscribe();
        let calm = *moves.borrow() == 0;
        calm.then_some(Calm(moves))
    }

    pub(crate) async fn calm(&self) -> Calm {
        let mut moves = self.0.subscribe();
        let _ = moves.wait_for(|count| *count == 0).await;
        Calm(moves)
    }
}

impl Calm {
    pub(crate) fn broken(&self) -> bool {
        self.0.has_changed().unwrap_or(true)
    }

    pub(crate) async fn breaks(&mut self) {
        let _ = self.0.changed().await;
    }
}

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.0.0.send_modify(|count| *count -= 1);
    }
}
