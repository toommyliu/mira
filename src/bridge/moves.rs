use tokio::sync::watch;

#[derive(Clone, Default)]
pub(crate) struct Moves(watch::Sender<Count>);

#[derive(Default)]
struct Count {
    in_flight: usize,
    departed: u64,
    landed: u64,
    begun: u64,
}

impl Count {
    fn moving(&self) -> bool {
        self.in_flight > 0 || self.departed > self.landed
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

    pub(crate) fn depart(&self) {
        self.0.send_modify(|count| {
            count.begun += u64::from(!count.moving());
            count.departed += 1;
        });
    }

    pub(crate) fn departed(&self) -> u64 {
        self.0.borrow().departed
    }

    pub(crate) fn departed_since(&self, before: u64) -> Option<u64> {
        let departed = self.departed();
        (departed > before).then_some(departed)
    }

    pub(crate) fn departing(&self) -> bool {
        let count = self.0.borrow();
        count.departed > count.landed
    }

    pub(crate) fn pending(&self, departure: u64) -> bool {
        self.0.borrow().landed < departure
    }

    pub(crate) fn guarded(&self) -> bool {
        self.0.borrow().in_flight > 0
    }

    pub(crate) async fn unguarded(&self) {
        let mut moves = self.0.subscribe();
        let _ = moves.wait_for(|count| count.in_flight == 0).await;
    }

    pub(crate) fn land_sent(&self, sent: Option<u64>) {
        if let Some(sent) = sent {
            self.land(sent);
        }
    }

    pub(crate) fn land(&self, through: u64) {
        self.0.send_if_modified(|count| {
            let through = through.min(count.departed);
            let landed = count.landed < through;
            if landed {
                count.landed = through;
            }
            landed
        });
    }

    pub(crate) fn land_all(&self) {
        self.land(u64::MAX);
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
