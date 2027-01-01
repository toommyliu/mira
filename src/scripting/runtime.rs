use std::{
    any::Any,
    cell::RefCell,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use encoding_rs::UTF_8;
use rquickjs::{
    Array, CString, CatchResultExt, CaughtError, Coerced, Context, Ctx, Exception, Function,
    Module, Object, Persistent, Promise, Runtime, TypedArray, Utf8, Value as JsValue,
    function::{MutFn, Opt},
    object::Property,
    promise::PromiseState,
};
use tokio::sync::{oneshot, watch};

use super::{
    calls::{self, Call, CallId, CallResult, Replier, ScriptRequest, ToPlayer},
    dialog::{self, Dialog, ToDialogs},
    limits::{CappedAllocator, Clock, Deadlines, ExitRequest, Limits, Tripped},
    modules::{BOOTSTRAP, ModuleLoader, ModuleResolver, Modules, PRELUDE},
    skua,
};
use crate::{
    ids::RunId,
    packages::is_skua_script,
    script_inputs::{self, Supplied},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Completed,
    Failed {
        message: String,
        stack: Option<String>,
    },
    Stopped,
    Exited {
        logout: bool,
        close_tab: bool,
    },
    Killed(Limit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Limit {
    Turn,
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

pub(crate) type Log = Box<dyn Fn(Level, &str) + Send>;

const THREW_NULL: &str = "the script threw null";

pub(crate) type Player = Box<dyn Fn(ToPlayer) + Send>;

pub(crate) type Dialogs = Box<dyn Fn(ToDialogs) + Send>;

pub(crate) enum Command {
    Stop,
    Shutdown,
    Reply { id: CallId, reply: CallResult },
    Skua(skua::Event),
}

#[derive(Clone)]
pub(super) struct RunChannels {
    pub(super) run: RunId,
    pub(super) player: Rc<dyn Fn(ToPlayer)>,
    pub(super) dialogs: Rc<dyn Fn(ToDialogs)>,
    pub(super) activity: watch::Sender<Option<String>>,
    pub(super) commands: mpsc::Sender<Command>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Launch {
    pub(crate) entry: PathBuf,
    pub(crate) inputs: Supplied,
}

pub(crate) struct ScriptExecution {
    pub(crate) launch: Launch,
    pub(crate) packages: PathBuf,
    pub(crate) limits: Limits,
    pub(crate) log: Log,
    pub(crate) player: Player,
    pub(crate) dialogs: Dialogs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunTerminal {
    pub(crate) outcome: Outcome,
    pub(crate) shutdown: bool,
}

impl RunTerminal {
    pub(super) fn new(outcome: Outcome, clock: &Clock) -> Self {
        Self {
            outcome,
            shutdown: clock.cut_short(),
        }
    }
}

pub(crate) struct Run {
    pub(crate) activity: watch::Receiver<Option<String>>,
    commands: mpsc::Sender<Command>,
    clock: Arc<Clock>,
    refusing: Arc<AtomicBool>,
    startup: Option<Arc<skua::Startup>>,
    terminal: Arc<OnceLock<RunTerminal>>,
}

impl Run {
    pub(crate) fn start(
        execution: ScriptExecution,
        finish: impl FnOnce(Outcome) + Send + 'static,
    ) -> std::io::Result<(Self, Option<oneshot::Receiver<bool>>, crate::worker::Worker)> {
        let ScriptExecution {
            launch,
            packages,
            limits,
            log,
            player,
            dialogs,
        } = execution;
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let run = RunId(RUNS.fetch_add(1, Ordering::Relaxed));
        let refusing = Arc::new(AtomicBool::new(false));
        let refused = refusing.clone();
        let player: Player = Box::new(move |message| {
            if !(refused.load(Ordering::SeqCst) && matches!(message, ToPlayer::Call(_))) {
                player(message);
            }
        });
        let (commands, inbox) = mpsc::channel();
        let replies = commands.clone();
        let clock = Clock::new();
        let shared = clock.clone();
        let terminal = Arc::<OnceLock<RunTerminal>>::default();
        let published = terminal.clone();
        let startup = is_skua_script(&launch.entry).then(Arc::<skua::Startup>::default);
        let (skua_run, skua_inputs) = startup
            .as_ref()
            .map(|startup| {
                let (report, inputs) = oneshot::channel();
                ((report, startup.clone()), inputs)
            })
            .unzip();
        let (publish, activity) = watch::channel(None);
        let span = tracing::Span::current();
        let worker = crate::worker::Worker::spawn("mira-script", move || {
            let _span = span.entered();
            let channels = RunChannels {
                run,
                player: Rc::new(player),
                dialogs: Rc::new(dialogs),
                activity: publish,
                commands: replies,
            };
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                if let Some((report, startup)) = skua_run {
                    return skua::execute(
                        &launch,
                        &shared,
                        &inbox,
                        log,
                        channels.clone(),
                        report,
                        &startup,
                    );
                }
                execute(
                    &launch,
                    &packages,
                    limits,
                    &shared,
                    &inbox,
                    log,
                    channels.clone(),
                )
            }))
            .unwrap_or_else(panicked);
            let _ = published.set(RunTerminal::new(outcome.clone(), &shared));
            (channels.player)(ToPlayer::Ended(run));
            finish(outcome);
        })?;
        let run = Self {
            activity,
            commands,
            clock,
            refusing,
            startup,
            terminal,
        };
        Ok((run, skua_inputs, worker))
    }

    pub(crate) fn stop(&self) {
        self.clock.request_stop();
        self.signal(Command::Stop);
    }

    fn signal(&self, command: Command) {
        if let Some(startup) = &self.startup {
            startup.interrupt();
        }
        let _ = self.commands.send(command);
    }

    pub(crate) fn shut_down(&self) {
        self.clock.stop_now();
        self.refuse_game_calls();
        self.signal(Command::Shutdown);
    }

    pub(crate) fn terminal(&self) -> Arc<OnceLock<RunTerminal>> {
        self.terminal.clone()
    }

    pub(crate) fn refuse_game_calls(&self) {
        self.refusing.store(true, Ordering::SeqCst);
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.shut_down();
    }
}

enum Phase {
    Importing(Persistent<Promise<'static>>),
    Running(Persistent<Function<'static>>),
}

impl Phase {
    fn import_failure(&self, context: &Context, modules: &Modules) -> Option<Outcome> {
        let Phase::Importing(import) = self else {
            return None;
        };
        context.with(|ctx| {
            let promise = import.clone().restore(&ctx).ok()?;
            (promise.state() == PromiseState::Rejected).then(|| rejection(&ctx, &promise, modules))
        })
    }
}

fn rejection<'js>(ctx: &Ctx<'js>, promise: &Promise<'js>, modules: &Modules) -> Outcome {
    describe(
        promise.result::<()>().unwrap().catch(ctx).unwrap_err(),
        modules,
    )
}

type Settled = Rc<RefCell<Option<Outcome>>>;

struct PreparedScript {
    modules: Modules,
    entry: String,
    inputs: String,
}

fn execute(
    launch: &Launch,
    packages: &Path,
    limits: Limits,
    clock: &Arc<Clock>,
    commands: &mpsc::Receiver<Command>,
    log: Log,
    channels: RunChannels,
) -> Outcome {
    let modules = match Modules::for_entry(&launch.entry, packages) {
        Ok(modules) => modules,
        Err(message) => return failed(message),
    };
    let entry = match modules.entry(&launch.entry) {
        Ok(entry) => entry,
        Err(message) => return failed(message),
    };
    let path = Path::new(&entry);
    let display = modules.display(&entry);
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => return failed(format!("couldn't read {display}: {error}")),
    };
    if clock.stop_requested() {
        return Outcome::Stopped;
    }
    let inputs = match script_inputs::prepare(&display, path, &text, &launch.inputs) {
        Ok(values) => serde_json::Value::Object(values).to_string(),
        Err(message) => return failed(message),
    };
    if clock.stop_requested() {
        return Outcome::Stopped;
    }
    modules.retain_entry(entry.clone(), text);
    let Ok(runtime) = Runtime::new_with_alloc(CappedAllocator::new(limits.memory)) else {
        return failed("couldn't start the script runtime".into());
    };
    runtime.set_max_stack_size(limits.stack);
    let clock = Deadlines::new(clock.clone(), limits);
    runtime.set_interrupt_handler(Some(clock.interrupt_handler()));
    runtime.set_loader(
        ModuleResolver(modules.clone()),
        ModuleLoader(modules.clone()),
    );
    let Ok(context) = Context::full(&runtime) else {
        return failed("couldn't start the script runtime".into());
    };
    let script = PreparedScript {
        modules,
        entry,
        inputs,
    };
    run(&context, &script, &clock, commands, log, channels)
}

fn run(
    context: &Context,
    script: &PreparedScript,
    clock: &Rc<Deadlines>,
    commands: &mpsc::Receiver<Command>,
    log: Log,
    channels: RunChannels,
) -> Outcome {
    let PreparedScript {
        modules,
        entry,
        inputs,
    } = script;
    let settled: Settled = Rc::default();
    let started = Instant::now();
    let log = Rc::new(log);
    let setup = context.with(|ctx| {
        setup(&ctx, entry, inputs, started, log.clone(), channels, clock)
            .map_err(|error| describe(error, modules))
    });
    let (hooks, start, import) = match setup {
        Ok(setup) => setup,
        Err(outcome) => return interrupted(clock, outcome),
    };
    let mut phase = Phase::Importing(import);
    let mut stopping = false;
    let settle = |stopping| {
        let outcome = settled.borrow_mut().take()?;
        clock.finish();
        Some(finalize(outcome, stopping, &**log))
    };
    loop {
        let drained = context.with(|ctx| clock.turn(|| ctx.drain_jobs()));
        if let Some(outcome) = settle(stopping) {
            return outcome;
        }
        if let Err(error) = drained {
            if !clock.ended_before_shutdown()
                && let Some(outcome) = clock_outcome(clock)
            {
                return outcome;
            }
            let outcome = context.with(|ctx| {
                let error = error
                    .into_value(&ctx)
                    .map_or_else(|error| error, |value| ctx.throw(value));
                describe(CaughtError::from_error(&ctx, error), modules)
            });
            return finalize(outcome, stopping, &**log);
        }
        if clock.ended_before_shutdown()
            && let Some(outcome) = phase.import_failure(context, modules)
        {
            return finalize(outcome, stopping, &**log);
        }
        if let Some(outcome) = clock_outcome(clock) {
            return outcome;
        }
        if let Phase::Importing(import) = &phase {
            let next = context.with(|ctx| -> Result<Option<Phase>, Outcome> {
                let promise = import
                    .clone()
                    .restore(&ctx)
                    .map_err(|_| failed("lost the script module".into()))?;
                match promise.state() {
                    PromiseState::Pending => Ok(None),
                    PromiseState::Rejected => Err(rejection(&ctx, &promise, modules)),
                    PromiseState::Resolved => {
                        let namespace: Object = promise
                            .result()
                            .unwrap()
                            .catch(&ctx)
                            .map_err(|error| describe(error, modules))?;
                        let exported: rquickjs::Value = namespace
                            .get("default")
                            .unwrap_or_else(|_| rquickjs::Value::new_undefined(ctx.clone()));
                        let start = start
                            .clone()
                            .restore(&ctx)
                            .map_err(|_| failed("lost the bootstrap".into()))?;
                        let settle = settle_function(&ctx, settled.clone(), modules.clone())
                            .map_err(|error| describe(CaughtError::Error(error), modules))?;
                        let interrupt: Function = clock
                            .turn(|| start.call((exported, settle)))
                            .catch(&ctx)
                            .map_err(|error| describe(error, modules))?;
                        Ok(Some(Phase::Running(Persistent::save(&ctx, interrupt))))
                    }
                }
            });
            match next {
                Ok(Some(next)) => {
                    phase = next;
                    continue;
                }
                Ok(None) => {}
                Err(outcome) => {
                    return settle(stopping).unwrap_or_else(|| interrupted(clock, outcome));
                }
            }
        }
        let next_timer = context.with(|ctx| {
            hooks
                .next_timer
                .clone()
                .restore(&ctx)
                .ok()
                .and_then(|next: Function| clock.turn(|| next.call::<_, f64>(())).ok())
        });
        let mut wait = next_timer.and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok());
        if let Some(left) = clock.remaining() {
            wait = Some(wait.map_or(left, |wait| wait.min(left)));
        }
        let command = match wait {
            Some(wait) => commands.recv_timeout(wait),
            None => commands
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        if let Some(outcome) = clock_outcome(clock) {
            return outcome;
        }
        let delivered = match command {
            Ok(Command::Stop) if !stopping && !clock.exiting() => {
                stopping = true;
                match &phase {
                    Phase::Running(interrupt) => context.with(|ctx| {
                        if let Ok(interrupt) = interrupt.clone().restore(&ctx) {
                            let _ = clock.turn(|| interrupt.call::<_, ()>(()));
                        }
                    }),
                    Phase::Importing(_) => return Outcome::Stopped,
                }
                Ok(())
            }
            Ok(Command::Reply { id, reply }) => {
                clock.replied(id, stopping);
                call_hook(&hooks.take_pending, context, clock, modules, |take| {
                    let Some(settle) = take.call::<_, Option<Function>>((id.0,))? else {
                        return Ok(());
                    };
                    let value = Object::new(settle.ctx().clone())?;
                    match calls::settle(reply) {
                        calls::Settled::Success { ok } => {
                            value.prop("ok", data_property(js_value(settle.ctx(), &ok)?))?
                        }
                        calls::Settled::Failure { error } => {
                            value.prop("error", data_property(error))?
                        }
                    }
                    settle.call((value,))
                })
            }
            Ok(Command::Stop | Command::Skua(_)) | Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
            Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Outcome::Stopped;
            }
        };
        let fired = delivered.and_then(|()| {
            call_hook(&hooks.run_timers, context, clock, modules, |run| {
                run.call(())
            })
        });
        if let Err(outcome) = fired {
            return settle(stopping)
                .unwrap_or_else(|| interrupted(clock, finalize(outcome, stopping, &**log)));
        }
    }
}

// Like JSON.parse, define own data properties even for "__proto__" or an inherited setter.
fn data_property<T>(value: T) -> Property<T> {
    Property::from(value).writable().configurable().enumerable()
}

fn js_value<'js>(ctx: &Ctx<'js>, value: &serde_json::Value) -> rquickjs::Result<JsValue<'js>> {
    use serde_json::Value;

    Ok(match value {
        Value::Null => JsValue::new_null(ctx.clone()),
        Value::Bool(flag) => JsValue::new_bool(ctx.clone(), *flag),
        Value::Number(n) => {
            JsValue::new_number(ctx.clone(), n.as_f64().expect("finite JSON number"))
        }
        Value::String(s) => rquickjs::String::from_str(ctx.clone(), s)?.into_value(),
        Value::Array(values) => {
            let array = Array::new(ctx.clone())?;
            for (index, entry) in values.iter().enumerate() {
                array
                    .as_object()
                    .prop(index as u32, data_property(js_value(ctx, entry)?))?;
            }
            array.into_value()
        }
        Value::Object(fields) => {
            let object = Object::new(ctx.clone())?;
            for (key, entry) in fields {
                object.prop(key.as_str(), data_property(js_value(ctx, entry)?))?;
            }
            object.into_value()
        }
    })
}

struct Hooks {
    next_timer: Persistent<Function<'static>>,
    run_timers: Persistent<Function<'static>>,
    take_pending: Persistent<Function<'static>>,
}

fn call_hook(
    hook: &Persistent<Function<'static>>,
    context: &Context,
    clock: &Deadlines,
    modules: &Modules,
    invoke: impl FnOnce(Function<'_>) -> rquickjs::Result<()>,
) -> Result<(), Outcome> {
    context.with(|ctx| {
        let function = hook
            .clone()
            .restore(&ctx)
            .map_err(|_| failed("lost the runtime hooks".into()))?;
        clock
            .turn(|| invoke(function))
            .catch(&ctx)
            .map_err(|error| describe(error, modules))
    })
}

fn activity_line(message: &str) -> Option<String> {
    let mut line: String = message
        .split_whitespace()
        .flat_map(|word| word.chars().chain([' ']))
        .take(96)
        .collect();
    if line.ends_with(' ') {
        line.pop();
    }
    (!line.is_empty()).then_some(line)
}

fn utf8_decoder<'js>(
    ctx: Ctx<'js>,
    fatal: bool,
    ignore_bom: bool,
) -> rquickjs::Result<Function<'js>> {
    let fresh = move || {
        if ignore_bom {
            UTF_8.new_decoder_without_bom_handling()
        } else {
            UTF_8.new_decoder_with_bom_removal()
        }
    };
    let mut decoder = fresh();
    Function::new(
        ctx,
        MutFn::new(
            move |ctx: Ctx<'js>, input: TypedArray<'js, u8>, stream: bool| {
                // SAFETY: Only this thread runs the script. No JS runs while we borrow its bytes.
                let bytes = unsafe { input.as_bytes() }
                    .ok_or_else(|| Exception::throw_type(&ctx, "Detached buffer"))?;
                let capacity = decoder
                    .max_utf8_buffer_length(bytes.len())
                    .ok_or(rquickjs::Error::Allocation)?;
                let mut text = String::new();
                text.try_reserve_exact(capacity)
                    .map_err(|_| rquickjs::Error::Allocation)?;
                let (_, _, malformed) = decoder.decode_to_string(bytes, &mut text, !stream);
                if !stream || (fatal && malformed) {
                    decoder = fresh();
                }
                if fatal && malformed {
                    return Err(Exception::throw_type(&ctx, "Invalid UTF-8"));
                }
                Ok(text)
            },
        ),
    )
}

fn setup<'js>(
    ctx: &Ctx<'js>,
    entry: &str,
    inputs: &str,
    started: Instant,
    log: Rc<Log>,
    channels: RunChannels,
    clock: &Rc<Deadlines>,
) -> Result<
    (
        Hooks,
        Persistent<Function<'static>>,
        Persistent<Promise<'static>>,
    ),
    CaughtError<'js>,
> {
    let prelude: Object = Module::import(ctx, PRELUDE)
        .catch(ctx)?
        .finish()
        .catch(ctx)?;
    let install: Function = prelude.get("install").catch(ctx)?;
    let host = Object::new(ctx.clone()).catch(ctx)?;
    host.set("inputs", inputs).catch(ctx)?;
    host.set(
        "encodeUtf8",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, text: rquickjs::String<'js>| {
            // rquickjs reports Unknown when the UTF-8 allocation fails. Keep QuickJS's OOM.
            let text = text.to_cstring().map_err(|_| rquickjs::Error::Exception)?;
            TypedArray::<u8>::new_copy(ctx, text.as_bytes())
        }),
    )
    .catch(ctx)?;
    host.set("utf8Decoder", Function::new(ctx.clone(), utf8_decoder))
        .catch(ctx)?;
    let exit = clock.clone();
    host.set(
        "beginExit",
        Function::new(ctx.clone(), move |logout: bool, close_tab: bool| {
            exit.begin_exit(ExitRequest { logout, close_tab })
        }),
    )
    .catch(ctx)?;
    let logout = clock.clone();
    host.set(
        "beginLogout",
        Function::new(ctx.clone(), move || logout.begin_logout()),
    )
    .catch(ctx)?;
    host.set(
        "now",
        Function::new(ctx.clone(), move || {
            started.elapsed().as_secs_f64() * 1000.0
        }),
    )
    .catch(ctx)?;
    host.set(
        "log",
        Function::new(ctx.clone(), move |level: String, message: String| {
            let level = match level.as_str() {
                "debug" => Level::Debug,
                "warn" => Level::Warn,
                "error" => Level::Error,
                _ => Level::Info,
            };
            log(level, &message);
        }),
    )
    .catch(ctx)?;
    let activity = channels.activity.clone();
    host.set(
        "status",
        Function::new(ctx.clone(), move |message: Option<String>| {
            let next = message.as_deref().and_then(activity_line);
            activity.send_if_modified(|current| {
                if *current == next {
                    return false;
                }
                *current = next;
                true
            });
        }),
    )
    .catch(ctx)?;
    let calling = channels.clone();
    let call_clock = clock.clone();
    let asking = channels.clone();
    let dismissing = channels.clone();
    host.set(
        "call",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  id: u64,
                  request: CString<'js, Utf8>,
                  text: Opt<rquickjs::String<'js>>|
                  -> rquickjs::Result<()> {
                let mut request: ScriptRequest =
                    serde_json::from_str(&request).map_err(|error| {
                        Exception::throw_type(
                            &ctx,
                            &format!("Mira can't send this request: {error}"),
                        )
                    })?;
                if let Some(text) = text.0 {
                    use super::fs::Request::{Append, Commit, Create, Write};
                    match &mut request {
                        ScriptRequest::Fs(
                            Write { text: body, .. }
                            | Append { text: body, .. }
                            | Create { text: body, .. }
                            | Commit { text: body, .. },
                        ) => *body = string_lossy(text).ok_or(rquickjs::Error::Exception)?,
                        _ => return Err(Exception::throw_type(&ctx, "Unexpected file contents")),
                    }
                }
                let id = CallId(id);
                if matches!(request, ScriptRequest::Follow(super::follow::Request::Stop)) {
                    call_clock.stopping_follow(id);
                }
                (calling.player)(ToPlayer::Call(Call {
                    run: calling.run,
                    id,
                    request,
                    reply: Replier::new(id, calling.commands.clone()),
                }));
                Ok(())
            },
        ),
    )
    .catch(ctx)?;
    host.set(
        "cancel",
        Function::new(ctx.clone(), move |id: u64| {
            (channels.player)(ToPlayer::Cancel {
                run: channels.run,
                id: CallId(id),
            })
        }),
    )
    .catch(ctx)?;
    host.set(
        "ask",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, id: u64, request: CString<'js, Utf8>| -> rquickjs::Result<()> {
                let request = request.as_str();
                let request: dialog::Request = serde_json::from_str(request).map_err(|error| {
                    Exception::throw_type(&ctx, &format!("Mira can't show {request}: {error}"))
                })?;
                let id = CallId(id);
                (asking.dialogs)(ToDialogs::Open(Dialog::new(
                    id,
                    request,
                    Replier::new(id, asking.commands.clone()),
                )));
                Ok(())
            },
        ),
    )
    .catch(ctx)?;
    host.set(
        "dismiss",
        Function::new(ctx.clone(), move |id: u64| {
            (dismissing.dialogs)(ToDialogs::Close(CallId(id)))
        }),
    )
    .catch(ctx)?;
    let hooks: Object = install.call((host,)).catch(ctx)?;
    let next: Function = hooks.get("nextTimer").catch(ctx)?;
    let run: Function = hooks.get("runTimers").catch(ctx)?;
    let take_pending: Function = hooks.get("takePending").catch(ctx)?;
    let bootstrap: Object = Module::import(ctx, BOOTSTRAP)
        .catch(ctx)?
        .finish()
        .catch(ctx)?;
    let start: Function = bootstrap.get("start").catch(ctx)?;
    let preserve: Function = bootstrap.get("preserveThrow").catch(ctx)?;
    ctx.store_userdata(preserve)
        .map_err(rquickjs::Error::from)
        .catch(ctx)?;
    let import = clock.turn(|| Module::import(ctx, entry)).catch(ctx)?;
    Ok((
        Hooks {
            next_timer: Persistent::save(ctx, next),
            run_timers: Persistent::save(ctx, run),
            take_pending: Persistent::save(ctx, take_pending),
        },
        Persistent::save(ctx, start),
        Persistent::save(ctx, import),
    ))
}

fn settle_function<'js>(
    ctx: &Ctx<'js>,
    settled: Settled,
    modules: Modules,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |kind: String, detail: Opt<rquickjs::Value<'js>>, stack: Opt<rquickjs::Value<'js>>| {
            let outcome = match kind.as_str() {
                "completed" => Outcome::Completed,
                "stopped" => Outcome::Stopped,
                "exited" => {
                    let request = detail.0.and_then(|detail| detail.into_object());
                    let flag = |key: &str| {
                        request
                            .as_ref()
                            .and_then(|request| request.get::<_, bool>(key).ok())
                            .unwrap_or(false)
                    };
                    Outcome::Exited {
                        logout: flag("logout"),
                        close_tab: flag("closeTab"),
                    }
                }
                _ if let Some(error) = detail.0.as_ref().and_then(|value| value.as_exception()) => {
                    describe(CaughtError::Exception(error.clone()), &modules)
                }
                _ => Outcome::Failed {
                    message: detail
                        .0
                        .and_then(|detail| detail.into_string())
                        .and_then(string_lossy)
                        .unwrap_or_default(),
                    stack: stack
                        .0
                        .and_then(|stack| stack.into_string())
                        .and_then(string_lossy)
                        .map(|stack| modules.rewrite_stack(&stack)),
                },
            };
            settled.borrow_mut().get_or_insert(outcome);
        },
    )
}

// A JavaScript string can end halfway through a surrogate pair. Read its code units
// so one broken character doesn't discard the whole string.
fn string_lossy(text: rquickjs::String<'_>) -> Option<String> {
    let ctx = text.ctx().as_raw().as_ptr();
    let mut len = 0;
    // SAFETY: QuickJS retains the string for this context until the matching free.
    // The returned length counts u16 elements, and the copy owns its text.
    unsafe {
        let ptr = rquickjs::qjs::JS_ToCStringLenUTF16(ctx, &mut len, text.as_raw());
        if ptr.is_null() {
            return None;
        }
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len as usize));
        rquickjs::qjs::JS_FreeCStringUTF16(ctx, ptr);
        Some(result)
    }
}

fn describe(error: CaughtError<'_>, modules: &Modules) -> Outcome {
    match error {
        CaughtError::Exception(exception) => {
            if unsafe { rquickjs::qjs::JS_IsOutOfMemoryError(exception.as_raw()) } {
                return Outcome::Killed(Limit::Memory);
            }
            let field = |name: &str| {
                let text = exception
                    .get::<_, Option<Coerced<rquickjs::String>>>(name)
                    .ok()??;
                string_lossy(text.0)
            };
            Outcome::Failed {
                message: field("message").unwrap_or_default(),
                stack: field("stack")
                    .filter(|stack| !stack.trim().is_empty())
                    .map(|stack| modules.rewrite_stack(&stack)),
            }
        }
        CaughtError::Value(value) if value.is_null() => failed(THREW_NULL.into()),
        CaughtError::Value(value) => failed(format!("{value:?}")),
        CaughtError::Error(rquickjs::Error::Allocation) => Outcome::Killed(Limit::Memory),
        CaughtError::Error(error) => failed(error.to_string()),
    }
}

fn interrupted(clock: &Deadlines, outcome: Outcome) -> Outcome {
    if clock.ended_before_shutdown() {
        return outcome;
    }
    clock_outcome(clock).unwrap_or(outcome)
}

fn clock_outcome(clock: &Deadlines) -> Option<Outcome> {
    clock.tripped().map(|tripped| match tripped {
        Tripped::Stop => match clock.exit_request() {
            Some(ExitRequest { logout, close_tab }) => Outcome::Exited { logout, close_tab },
            None => Outcome::Stopped,
        },
        Tripped::Turn => Outcome::Killed(Limit::Turn),
        Tripped::Cleanup => failed("Script.exit cleanup timed out".into()),
        Tripped::Logout => failed("Script.exit logout timed out".into()),
    })
}

pub(super) fn finalize(outcome: Outcome, stopping: bool, log: &dyn Fn(Level, &str)) -> Outcome {
    match outcome {
        Outcome::Exited { .. } => outcome,
        _ if !stopping => outcome,
        Outcome::Failed { message, stack } => {
            match stack {
                Some(stack) => log(Level::Error, &format!("{message}\n{stack}")),
                None => log(Level::Error, &message),
            }
            Outcome::Stopped
        }
        _ => Outcome::Stopped,
    }
}

pub(super) fn failed(message: String) -> Outcome {
    Outcome::Failed {
        message,
        stack: None,
    }
}

fn panicked(payload: Box<dyn Any + Send>) -> Outcome {
    let reason = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no details");
    failed(format!(
        "Mira hit a bug and stopped the script ({reason}). Start it again, and report the bug with Mira's log if it keeps happening."
    ))
}
