use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    io::{self, BufRead, BufReader, Read, Write},
    mem::MaybeUninit,
    net::Shutdown,
    os::{
        fd::{AsRawFd, RawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::sync::{Mutex as AsyncMutex, Notify, futures::Notified};

use super::{
    super::{
        limits::Clock,
        runtime::{Command, Level},
    },
    Event, Halt, REPAIR, Runner, SkuaScripts,
};
use crate::ids::RunId;

const PROTOCOL: u32 = 1;
const MAX_FRAME: usize = 16 << 20;
const SEND_BUFFER: usize = 128 << 10;
const MAX_RETAINED: usize = 256 << 10;
const BUDGET: u64 = 512 << 20;
const HANDSHAKE: Duration = Duration::from_secs(30);
const EXIT_WAIT: Duration = Duration::from_secs(10);
const WRITE_WAIT: Duration = Duration::from_secs(10);
const TAIL: usize = 40;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Inbound {
    Ready {
        protocol: u32,
    },
    Call {
        run: u64,
        id: u64,
        request: Json,
    },
    Ask {
        run: u64,
        id: u64,
        request: Json,
    },
    Cancel {
        run: u64,
        id: u64,
    },
    Log {
        run: u64,
        level: LogLevel,
        text: String,
    },
    Ended {
        run: u64,
        outcome: Ended,
    },
}

impl Inbound {
    fn run(&self) -> Option<RunId> {
        match self {
            Self::Ready { .. } => None,
            Self::Call { run, .. }
            | Self::Ask { run, .. }
            | Self::Cancel { run, .. }
            | Self::Log { run, .. }
            | Self::Ended { run, .. } => Some(RunId(*run)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl From<LogLevel> for Level {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Debug => Self::Debug,
            LogLevel::Info => Self::Info,
            LogLevel::Warn => Self::Warn,
            LogLevel::Error => Self::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Ended {
    Completed,
    Stopped,
    Failed {
        message: String,
        stack: Option<String>,
    },
}

pub(super) struct Worker {
    runner: Runner,
    child: Mutex<Option<Child>>,
    writer: Mutex<Writer<UnixStream>>,
    state: Mutex<State>,
}

struct Stopping {
    deadline: Instant,
    _files: Arc<SkuaScripts>,
}

#[derive(Default)]
struct State {
    routes: HashMap<RunId, mpsc::Sender<Command>>,
    ended: HashSet<RunId>,
    stopping: HashMap<RunId, Stopping>,
    retired: bool,
    lost: bool,
}

impl State {
    fn overdue(&self) -> bool {
        let now = Instant::now();
        self.stopping.values().any(|run| now >= run.deadline)
    }

    fn retire(&mut self) {
        if !self.retired && !self.lost {
            self.retired = true;
            DRAINING.fetch_add(1, Ordering::SeqCst);
        }
    }
}

static CURRENT: AsyncMutex<Option<Arc<Worker>>> = AsyncMutex::const_new(None);
static DRAINING: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
pub(in crate::scripting) struct Startup {
    cancelled: Notify,
    socket: Mutex<Option<UnixStream>>,
}

impl Startup {
    pub(in crate::scripting) fn interrupt(&self) {
        self.cancelled.notify_one();
        if let Some(socket) = lock(&self.socket).take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn cancelled(&self) -> Notified<'_> {
        self.cancelled.notified()
    }

    async fn current(&self) -> Result<tokio::sync::MutexGuard<'static, Option<Arc<Worker>>>, Halt> {
        // Another run may hold CURRENT for the entire handshake.
        tokio::select! {
            biased;
            _ = self.cancelled() => Err(Halt::Stopped),
            current = CURRENT.lock() => Ok(current),
        }
    }

    fn wait(
        &self,
        socket: UnixStream,
        clock: &Clock,
        read: impl FnOnce() -> Result<(), Option<String>>,
    ) -> Result<UnixStream, Option<String>> {
        *lock(&self.socket) = Some(socket);
        let result = if clock.stop_requested() {
            Err(None)
        } else {
            read()
        };
        let socket = lock(&self.socket).take().ok_or(None)?;
        result.map(|()| socket)
    }
}

pub(super) fn attach(
    runner: Runner,
    run: RunId,
    inbox: &mpsc::Sender<Command>,
    clock: &Clock,
    startup: &Startup,
) -> Result<Arc<Worker>, Halt> {
    let mut current = futures::executor::block_on(startup.current())?;
    if clock.stop_requested() {
        return Err(Halt::Stopped);
    }
    if super::compile::compiler_id(runner.bundle)? != runner.identity {
        return Err(Halt::Failed(
            "C# support changed. Run the script again.".into(),
        ));
    }
    if let Some(worker) = current.as_ref()
        && worker.runner == runner
        && worker.admit(run, inbox)
    {
        return Ok(worker.clone());
    }
    let worker = spawn(runner, clock, startup).map_err(|error| {
        if clock.stop_requested() {
            Halt::Stopped
        } else {
            error
        }
    })?;
    if !worker.admit(run, inbox) {
        return Err(Halt::Failed(format!(
            "The Skua runner quit while starting. {REPAIR}"
        )));
    }
    if let Some(previous) = current.replace(worker.clone()) {
        let mut state = lock(&previous.state);
        state.retire();
        previous.settle(&mut state);
    }
    Ok(worker)
}

fn spawn(runner: Runner, clock: &Clock, startup: &Startup) -> Result<Arc<Worker>, Halt> {
    let channel_error = |error| {
        Halt::Failed(format!(
            "Couldn't open a channel to the Skua runner: {error}."
        ))
    };
    let (ours, theirs) = UnixStream::pair().map_err(channel_error)?;
    // A single reply can fill the default 8 KiB send buffer many times.
    if let Err(error) = socket2::SockRef::from(&ours).set_send_buffer_size(SEND_BUFFER) {
        tracing::debug!(%error, "using the default Skua send buffer");
    }
    let mut process = runner.command();
    process
        .arg("worker")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let fd = theirs.as_raw_fd();
    // SAFETY: the hook runs in the forked child before exec and only calls dup2/fcntl,
    // which are async-signal-safe.
    unsafe {
        process.pre_exec(move || inherit(fd));
    }
    ours.set_write_timeout(Some(WRITE_WAIT))
        .map_err(channel_error)?;
    let mut reader = ours
        .try_clone()
        .map_err(|error| Halt::Failed(format!("Couldn't read from the Skua runner: {error}.")))?;
    let mut child = process.spawn().map_err(super::not_started)?;
    drop(theirs);
    let output = capture(&mut child);
    let ours = match startup.wait(ours, clock, || greet(&mut reader)) {
        Ok(ours) => ours,
        Err(problem) => {
            let _ = child.kill();
            return Err(match child.wait() {
                Ok(status) if !status.success() && problem.is_none() => {
                    super::startup_failure(status, &output())
                }
                _ => {
                    let message =
                        problem.unwrap_or_else(|| "The Skua runner quit while starting.".into());
                    Halt::Failed(format!("{message} {REPAIR}"))
                }
            });
        }
    };
    let worker = Arc::new(Worker {
        runner,
        child: Mutex::new(Some(child)),
        writer: Mutex::new(Writer::new(ours)),
        state: Mutex::default(),
    });
    let listening = worker.clone();
    thread::Builder::new()
        .name("mira-skua-worker".into())
        .spawn(move || listening.listen(reader, output))
        .map_err(|error| Halt::Failed(format!("Couldn't watch the Skua runner: {error}.")))?;
    Ok(worker)
}

fn inherit(fd: RawFd) -> io::Result<()> {
    // SAFETY: plain descriptor calls on a descriptor this process owns.
    let result = unsafe {
        if fd == 3 {
            libc::fcntl(3, libc::F_SETFD, 0)
        } else {
            libc::dup2(fd, 3)
        }
    };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn greet(reader: &mut UnixStream) -> Result<(), Option<String>> {
    reader.set_read_timeout(Some(HANDSHAKE)).map_err(|_| None)?;
    let greeting = read(reader);
    reader.set_read_timeout(None).map_err(|_| None)?;
    match greeting {
        Ok(Some(frame)) => match serde_json::from_value(frame) {
            Ok(Inbound::Ready { protocol }) if protocol == PROTOCOL => Ok(()),
            _ => Err(Some(
                "This Skua runner doesn't match this copy of Mira.".into(),
            )),
        },
        Ok(None) => Err(None),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Err(Some("The Skua runner didn't start in time.".into()))
        }
        Err(_) => Err(None),
    }
}

fn capture(child: &mut Child) -> impl FnOnce() -> String + use<> {
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let (reading, drained) = mpsc::channel::<()>();
    echo(
        child.stdout.take().expect("stdout is piped"),
        tail.clone(),
        reading.clone(),
    );
    echo(
        child.stderr.take().expect("stderr is piped"),
        tail.clone(),
        reading,
    );
    move || {
        // A script's subprocess can keep a pipe open after the runner exits.
        let _ = drained.recv_timeout(Duration::from_millis(250));
        lock(&tail).make_contiguous().join("\n")
    }
}

fn echo(
    pipe: impl Read + Send + 'static,
    tail: Arc<Mutex<VecDeque<String>>>,
    reading: mpsc::Sender<()>,
) {
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            tracing::info!(target: "mira::skua", "{line}");
            let mut tail = lock(&tail);
            if tail.len() == TAIL {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        drop(reading);
    });
}

impl Worker {
    #[cfg(test)]
    pub(super) fn connected(stream: UnixStream) -> Arc<Self> {
        Self::connected_with_output(stream, String::new)
    }

    #[cfg(test)]
    fn connected_with_output(
        stream: UnixStream,
        output: impl FnOnce() -> String + Send + 'static,
    ) -> Arc<Self> {
        let worker = Arc::new(Self {
            runner: Runner {
                bundle: std::path::Path::new(""),
                dotnet_root: std::path::Path::new(""),
                identity: Default::default(),
                home: std::path::Path::new(""),
            },
            child: Mutex::new(None),
            writer: Mutex::new(Writer::new(stream.try_clone().unwrap())),
            state: Mutex::default(),
        });
        let listening = worker.clone();
        thread::spawn(move || listening.listen(stream, output));
        worker
    }

    pub(super) fn admit(&self, run: RunId, inbox: &mpsc::Sender<Command>) -> bool {
        let mut state = lock(&self.state);
        if state.overdue() {
            state.retire();
        }
        if state.retired || state.lost {
            return false;
        }
        state.routes.insert(run, inbox.clone());
        true
    }

    pub(super) fn send(&self, frame: &impl Serialize) -> io::Result<()> {
        let mut writer = lock(&self.writer);
        let written = writer.write(frame);
        if let Err(error) = &written
            && error.kind() != io::ErrorKind::InvalidInput
        {
            tracing::warn!(%error, "lost the channel to the Skua runner");
            let _ = writer.stream.shutdown(Shutdown::Both);
        }
        written
    }

    pub(super) fn leave(&self, run: RunId) {
        let mut state = lock(&self.state);
        state.routes.remove(&run);
        state.ended.remove(&run);
        if !state.retired
            && DRAINING.load(Ordering::SeqCst) == 0
            && lock(&self.child)
                .as_ref()
                .and_then(|child| libc::pid_t::try_from(child.id()).ok())
                .and_then(footprint)
                .is_some_and(|bytes| bytes > BUDGET)
        {
            state.retire();
        }
        self.settle(&mut state);
    }

    pub(super) fn abandon(
        self: &Arc<Self>,
        run: RunId,
        deadline: Instant,
        files: Arc<SkuaScripts>,
    ) {
        let ended = {
            let mut state = lock(&self.state);
            if state.routes.remove(&run).is_none() {
                return;
            }
            let ended = state.ended.remove(&run);
            if !ended {
                state.stopping.insert(
                    run,
                    Stopping {
                        deadline,
                        _files: files,
                    },
                );
            }
            ended
        };
        if !ended {
            let _ = self.send(&json!({ "type": "stop", "run": run.0 }));
            let worker = Arc::clone(self);
            thread::spawn(move || {
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                worker.settle(&mut lock(&worker.state));
            });
        }
        self.settle(&mut lock(&self.state));
    }

    fn settle(&self, state: &mut State) {
        if state.overdue() {
            state.retire();
        }
        if !state.retired || !state.routes.is_empty() {
            return;
        }
        if state.stopping.is_empty() {
            let _ = lock(&self.writer).stream.shutdown(Shutdown::Both);
        } else if let Some(child) = lock(&self.child).as_mut() {
            let _ = child.kill();
        }
    }

    fn listen(&self, mut reader: UnixStream, output: impl FnOnce() -> String) {
        let failure = self
            .forward(&mut reader)
            .err()
            .filter(|error| error.kind() != io::ErrorKind::UnexpectedEof);
        lock(&self.state).retire();
        let _ = reader.shutdown(Shutdown::Both);
        let child = lock(&self.child).take();
        let status = child.and_then(|mut child| {
            let deadline = Instant::now() + EXIT_WAIT;
            while failure.is_none() {
                match child.try_wait() {
                    Ok(Some(status)) => return Some(status),
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(50))
                    }
                    _ => break,
                }
            }
            let _ = child.kill();
            child.wait().ok()
        });
        let message = match (failure, status) {
            (Some(error), _) => {
                super::with_output(format!("Lost the Skua runner: {error}"), &output())
            }
            (None, Some(status)) if !status.success() => super::quit(status, &output()),
            _ => "The Skua runner quit.".to_owned(),
        };
        self.lose(&message);
    }

    fn forward(&self, reader: &mut UnixStream) -> io::Result<()> {
        let mut reader = BufReader::new(reader);
        let mut scratch = [0; 256];
        while let Some(body) = read_body(&mut reader, &mut scratch)? {
            let decoded = match serde_json::from_slice(&body) {
                Ok(frame) => Ok(frame),
                Err(_) => serde_json::from_value(parse_json(&body)?),
            };
            match decoded {
                Ok(frame) => self.route(frame),
                Err(error) => {
                    tracing::warn!(%error, "the Skua runner sent a frame Mira can't read")
                }
            }
        }
        Ok(())
    }

    fn route(&self, frame: Inbound) {
        let Some(run) = frame.run() else {
            return;
        };
        let mut state = lock(&self.state);
        if let Some(inbox) = state.routes.get(&run).cloned() {
            if matches!(frame, Inbound::Ended { .. }) {
                state.ended.insert(run);
            }
            let _ = inbox.send(Command::Skua(Event::Frame(frame)));
            return;
        }
        if !state.stopping.contains_key(&run) {
            return;
        }
        match frame {
            Inbound::Ended { .. } => {
                state.stopping.remove(&run);
                self.settle(&mut state);
            }
            Inbound::Call { id, .. } | Inbound::Ask { id, .. } => {
                drop(state);
                let _ = self.send(&json!({
                    "type": "reply", "run": run.0, "id": id, "error": "The script was stopped.",
                }));
            }
            _ => {}
        }
    }

    fn lose(&self, message: &str) {
        let routes = {
            let mut state = lock(&self.state);
            if state.retired && !state.lost {
                DRAINING.fetch_sub(1, Ordering::SeqCst);
            }
            state.lost = true;
            state.stopping.clear();
            state.ended.clear();
            std::mem::take(&mut state.routes)
        };
        for inbox in routes.into_values() {
            let _ = inbox.send(Command::Skua(Event::Lost(message.to_owned())));
        }
    }
}

fn footprint(pid: libc::pid_t) -> Option<u64> {
    let mut info = MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: the buffer is a zeroed rusage_info_v2, the layout RUSAGE_INFO_V2 writes.
    let read =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) };
    // SAFETY: proc_pid_rusage filled the buffer when it returned 0.
    (read == 0).then(|| unsafe { info.assume_init() }.ri_phys_footprint)
}

pub(super) fn read(stream: &mut impl Read) -> io::Result<Option<Json>> {
    read_body(stream, &mut [])?
        .as_deref()
        .map(parse_json)
        .transpose()
}

fn parse_json(body: &[u8]) -> io::Result<Json> {
    serde_json::from_slice(body).map_err(io::Error::other)
}

fn read_body<'a>(
    stream: &mut impl Read,
    scratch: &'a mut [u8],
) -> io::Result<Option<Cow<'a, [u8]>>> {
    let mut length = [0; 4];
    match stream.read_exact(&mut length) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        result => result?,
    }
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a frame was larger than 16 MiB",
        ));
    }
    if let Some(body) = scratch.get_mut(..length) {
        stream.read_exact(body)?;
        return Ok(Some(Cow::Borrowed(body)));
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(Some(Cow::Owned(body)))
}

struct Writer<W> {
    stream: W,
    buffer: Vec<u8>,
}

impl<W: Write> Writer<W> {
    fn new(stream: W) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
        }
    }

    fn write(&mut self, frame: &impl Serialize) -> io::Result<()> {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.clear();
        buffer.extend_from_slice(&[0; 4]);
        serde_json::to_writer(&mut buffer, frame)?;
        let length = u32::try_from(buffer.len() - 4)
            .ok()
            .filter(|length| *length as usize <= MAX_FRAME)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a frame over 16 MiB"))?;
        buffer[..4].copy_from_slice(&length.to_be_bytes());
        self.stream.write_all(&buffer)?;
        if buffer.capacity() <= MAX_RETAINED {
            self.buffer = buffer;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn write(stream: &mut impl Write, frame: &Json) -> io::Result<()> {
    Writer::new(stream).write(frame)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_waiting_run_can_stop_while_another_run_starts_the_worker() {
        let _starting = CURRENT.lock().await;
        let startup = Startup::default();
        let waiting = startup.current();
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending());
        startup.interrupt();
        assert!(matches!(
            futures::poll!(waiting),
            std::task::Poll::Ready(Err(Halt::Stopped))
        ));
    }

    #[test]
    fn the_worker_must_greet_mira_with_protocol_v1() {
        let (mut socket, mut runner) = UnixStream::pair().unwrap();
        let mut ready = super::super::tests::protocol()["ready"].take();
        write(&mut runner, &ready).unwrap();
        assert_eq!(greet(&mut socket), Ok(()));
        ready["protocol"] = json!(2);
        write(&mut runner, &ready).unwrap();
        assert!(greet(&mut socket).is_err());
    }

    #[test]
    fn an_unknown_message_is_skipped_but_invalid_json_disconnects_the_runner() {
        let (socket, mut runner) = UnixStream::pair().unwrap();
        let worker = Worker::connected(socket);
        let (inbox, events) = mpsc::channel();
        assert!(worker.admit(RunId(1), &inbox));
        write(&mut runner, &json!({"type": "unknown"})).unwrap();
        write(&mut runner, &json!({"type": "cancel", "run": 1, "id": 2})).unwrap();
        runner.write_all(b"\0\0\0\x01{").unwrap();

        let receive = || events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            receive(),
            Command::Skua(Event::Frame(Inbound::Cancel { run: 1, id: 2 }))
        ));
        assert!(matches!(receive(), Command::Skua(Event::Lost(_))));
    }

    #[test]
    fn an_oversized_frame_disconnects_the_runner_and_reports_the_limit() {
        let (socket, mut runner) = UnixStream::pair().unwrap();
        let worker = Worker::connected_with_output(socket, || "runner diagnostic".into());
        let (inbox, events) = mpsc::channel();
        assert!(worker.admit(RunId(1), &inbox));
        runner
            .write_all(&(MAX_FRAME as u32 + 1).to_be_bytes())
            .unwrap();
        let Command::Skua(Event::Lost(reason)) =
            events.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("the worker should reject the oversized frame");
        };
        assert!(reason.contains("16 MiB"));
        assert!(reason.contains("runner diagnostic"));
        assert!(!worker.admit(RunId(2), &inbox));
        runner
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(read(&mut runner).unwrap(), None);
    }

    #[test]
    fn stopping_interrupts_an_incomplete_greeting() {
        let (socket, mut runner) = UnixStream::pair().unwrap();
        let mut reader = socket.try_clone().unwrap();
        runner.write_all(&[0, 0]).unwrap();
        let startup = Startup::default();
        let clock = Clock::new();
        let (reading, ready) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| {
                let result = startup.wait(socket, &clock, || {
                    reading.send(()).unwrap();
                    greet(&mut reader)
                });
                done.send(result.is_err()).unwrap();
            });
            ready.recv().unwrap();
            clock.stop_now();
            startup.interrupt();
            let interrupted = finished.recv_timeout(Duration::from_secs(2));
            drop(runner);
            assert_eq!(interrupted, Ok(true));
        });
    }
}
