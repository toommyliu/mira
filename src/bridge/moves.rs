use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Moves(watch::Sender<Count>);

#[derive(Default)]
struct Count {
    in_flight: usize,
    begun: u64,
}

#[must_use]
pub(crate) struct Moving<'a>(&'a Moves);

pub(crate) struct Calm(watch::Receiver<Count>);

impl Moves {
    pub(crate) fn begin(&self) -> Moving<'_> {
        self.0.send_modify(|count| {
            count.in_flight += 1;
            count.begun += 1;
        });
        Moving(self)
    }

    pub(crate) fn moving(&self) -> bool {
        self.0.borrow().in_flight > 0
    }

    pub(crate) fn begun(&self) -> u64 {
        self.0.borrow().begun
    }

    pub(crate) fn calm_now(&self) -> Option<Calm> {
        let moves = self.0.subscribe();
        let calm = moves.borrow().in_flight == 0;
        calm.then_some(Calm(moves))
    }

    pub(crate) async fn calm(&self) -> Calm {
        let mut moves = self.0.subscribe();
        let _ = moves.wait_for(|count| count.in_flight == 0).await;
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
        self.0.0.send_modify(|count| count.in_flight -= 1);
    }
}
