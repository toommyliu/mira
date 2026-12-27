use std::{
    cell::RefCell,
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use notify::{RecursiveMode, Watcher as _};
use serde::Deserialize;
use serde_json::Value;
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use super::{Entry, FILES, Failure, FileValue, Reason, answer, locate, missing};
use crate::data_file::FileRevision;
use crate::scripting::reply::Answer;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Open { id: u64, path: String },
    Next { id: u64 },
    Close { id: u64 },
}

#[derive(Default)]
pub(crate) struct Listeners(RefCell<HashMap<u64, Subscription>>);

pub(crate) async fn serve(listeners: &Listeners, request: Request) -> Value {
    match request {
        Request::Open { id, path } => reply!(
            Answer<FileValue<Option<Entry>>, Reason>,
            answer(listeners.open(id, path).await)
        ),
        Request::Next { id } => reply!(
            Answer<FileValue<Option<Entry>>, Reason>,
            answer(listeners.next(id).await)
        ),
        Request::Close { id } => reply!((), {
            listeners.0.borrow_mut().remove(&id);
        }),
    }
}

fn stopped() -> Failure {
    Failure {
        reason: Reason::Io,
        message: "the file watcher stopped".into(),
    }
}

impl Listeners {
    async fn open(&self, id: u64, path: String) -> Result<Option<Entry>, Failure> {
        let files = FILES.get().ok_or_else(stopped)?;
        let mut subscription = files
            .watches
            .subscribe(files.workers.handle(), &files.root, path)
            .await?;
        let first = subscription.current()?;
        self.0.borrow_mut().insert(id, subscription);
        Ok(first)
    }

    async fn next(&self, id: u64) -> Result<Option<Entry>, Failure> {
        // The pending call owns the subscription, so cancellation also releases it.
        let mut subscription = self.0.borrow_mut().remove(&id).ok_or_else(stopped)?;
        subscription.state.changed().await.map_err(|_| stopped())?;
        let next = subscription.current()?;
        self.0.borrow_mut().insert(id, subscription);
        Ok(next)
    }
}

type State = Result<Option<(FileRevision, Entry)>, Failure>;

struct Subscription {
    state: watch::Receiver<State>,
    _registration: Registration,
}

// Drop after the receiver so the worker observes the new subscriber count.
struct Registration {
    path: String,
    sender: Arc<mpsc::Sender<Message>>,
}

impl Subscription {
    fn current(&mut self) -> Result<Option<Entry>, Failure> {
        self.state
            .borrow_and_update()
            .clone()
            .map(|found| found.map(|(_, entry)| entry))
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self
            .sender
            .send(Message::Remove(std::mem::take(&mut self.path)));
    }
}

enum Message {
    Add(Registration, oneshot::Sender<Result<Subscription, Failure>>),
    Remove(String),
    Refresh,
    Error(String),
}

// Only active subscriptions keep the channel open. Starting and stopping FSEvents
// and all metadata reads happen on the file workers, away from the player.
#[derive(Default)]
pub(super) struct Hub(Mutex<Weak<mpsc::Sender<Message>>>);

impl Hub {
    async fn subscribe(
        &self,
        workers: &Handle,
        root: &Path,
        path: String,
    ) -> Result<Subscription, Failure> {
        locate(root, "watch", &path)?;
        let sender = {
            let mut hub = self.0.lock().unwrap();
            hub.upgrade().unwrap_or_else(|| {
                let (tx, rx) = mpsc::channel();
                let tx = Arc::new(tx);
                *hub = Arc::downgrade(&tx);
                let weak = hub.clone();
                let root = root.to_owned();
                workers.spawn_blocking(move || observe(root, weak, rx));
                tx
            })
        };
        let (reply, opened) = oneshot::channel();
        sender
            .send(Message::Add(
                Registration {
                    path,
                    sender: sender.clone(),
                },
                reply,
            ))
            .map_err(|_| stopped())?;
        opened.await.map_err(|_| stopped())?
    }
}

fn read(root: &Path, path: &str) -> State {
    match fs::metadata(root.join(path)) {
        Ok(metadata) => {
            let name = path.rsplit('/').next().unwrap_or(path);
            Ok(Entry::of(name, &metadata)
                .map(|entry| (FileRevision::from_metadata(&metadata), entry)))
        }
        Err(error) if missing(&error) => Ok(None),
        Err(error) => Err(Failure::io("watch", path, &error)),
    }
}

fn observe(root: PathBuf, sender: Weak<mpsc::Sender<Message>>, messages: mpsc::Receiver<Message>) {
    let pending = Arc::new(AtomicBool::new(false));
    let scheduled = pending.clone();
    let start = || -> Result<_, io::Error> {
        fs::create_dir_all(&root)?;
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Some(sender) = sender.upgrade() else {
                    return;
                };
                match event {
                    Ok(_) if !scheduled.swap(true, Ordering::Relaxed) => {
                        let _ = sender.send(Message::Refresh);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        let _ = sender.send(Message::Error(error.to_string()));
                    }
                }
            })
            .map_err(io::Error::other)?;
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(io::Error::other)?;
        Ok(watcher)
    };
    let watcher = start();
    let mut paths = HashMap::<String, watch::Sender<State>>::new();
    for message in messages {
        match message {
            Message::Add(registration, reply) => {
                let path = &registration.path;
                if let Err(error) = &watcher {
                    let _ = reply.send(Err(Failure::io("watch", path, error)));
                    continue;
                }
                let state = read(&root, path);
                let stream = paths
                    .entry(path.clone())
                    .or_insert_with(|| watch::channel(state.clone()).0);
                publish(stream, state);
                let _ = reply.send(Ok(Subscription {
                    state: stream.subscribe(),
                    _registration: registration,
                }));
            }
            Message::Remove(path) => {
                if paths
                    .get(&path)
                    .is_some_and(|stream| stream.receiver_count() == 0)
                {
                    paths.remove(&path);
                }
            }
            Message::Refresh => {
                pending.store(false, Ordering::Relaxed);
                for (path, stream) in &paths {
                    publish(stream, read(&root, path));
                }
            }
            Message::Error(message) => {
                for (path, stream) in &paths {
                    publish(
                        stream,
                        Err(Failure::new(Reason::Io, "watch", path, &message)),
                    );
                }
            }
        }
    }
}

fn publish(stream: &watch::Sender<State>, state: State) {
    stream.send_if_modified(|current| {
        if *current == state {
            return false;
        }
        *current = state;
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn listeners_share_external_edits_and_release_the_watcher() {
        let root = tempfile::tempdir().unwrap();
        let hub = Hub::default();
        let handle = Handle::current();
        let subscribe = || hub.subscribe(&handle, root.path(), "config".into());
        let mut first = subscribe().await.unwrap();
        let mut second = subscribe().await.unwrap();
        assert!(first.state.same_channel(&second.state));
        assert!(first.current().unwrap().is_none());
        assert!(second.current().unwrap().is_none());
        let changed = async |listener: &mut Subscription| {
            tokio::time::timeout(Duration::from_secs(5), listener.state.changed())
                .await
                .unwrap()
                .unwrap();
            listener.current().unwrap().map(|entry| entry.size)
        };
        let path = root.path().join("config");
        let draft = root.path().join("draft");
        fs::write(&draft, "one").unwrap();
        fs::rename(draft, &path).unwrap();
        assert_eq!(changed(&mut first).await, Some(3));
        crate::data_file::write(&path, b"two").unwrap();
        assert_eq!(changed(&mut first).await, Some(3));
        crate::data_file::write(&path, b"two!").unwrap();
        assert_eq!(changed(&mut first).await, Some(4));
        assert_eq!(changed(&mut second).await, Some(4));
        drop(first);
        fs::remove_file(path).unwrap();
        assert_eq!(changed(&mut second).await, None);
        drop(second);
        tokio::time::timeout(Duration::from_secs(2), async {
            while hub.0.lock().unwrap().strong_count() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}
