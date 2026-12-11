use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct Moves(watch::Sender<Count>);

#[derive(Default)]
struct Count {
    in_flight: usize,
    departed: bool,
    begun: u64,
}

impl Count {
    fn moving(&self) -> bool {
        self.in_flight > 0 || self.departed
    }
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

    pub(crate) fn depart(&self) -> bool {
        self.0.send_if_modified(|count| {
            let uncovered = !count.moving();
            if uncovered {
                count.departed = true;
                count.begun += 1;
            }
            uncovered
        });
        self.departed()
    }

    pub(crate) fn departed(&self) -> bool {
        self.0.borrow().departed
    }

    pub(crate) fn hold(&self) {
        self.0.send_if_modified(|count| {
            let held = count.departed;
            if !held {
                count.begun += u64::from(!count.moving());
                count.departed = true;
            }
            !held
        });
    }

    pub(crate) fn guarded(&self) -> bool {
        self.0.borrow().in_flight > 0
    }

    pub(crate) async fn unguarded(&self) {
        let mut moves = self.0.subscribe();
        let _ = moves.wait_for(|count| count.in_flight == 0).await;
    }

    pub(crate) fn land(&self) {
        self.0
            .send_if_modified(|count| std::mem::take(&mut count.departed));
    }

    pub(crate) fn moving(&self) -> bool {
        self.0.borrow().moving()
    }

    pub(crate) fn begun(&self) -> u64 {
        self.0.borrow().begun
    }

    pub(crate) fn calm_now(&self) -> Option<Calm> {
        let moves = self.0.subscribe();
        let calm = !moves.borrow().moving();
        calm.then_some(Calm(moves))
    }

    pub(crate) async fn calm(&self) -> Calm {
        let mut moves = self.0.subscribe();
        let _ = moves.wait_for(|count| !count.moving()).await;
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
