use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, AsyncApp, Task};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        setups::{Setup, Step},
    },
    packages::is_skua_script,
    script_inputs::{self, Definition, ScriptInputs},
    scripting,
    tabs::{
        access::{Accepted, PendingRuns, Target},
        inspector::{InputError, InputRead},
        jobs::{BatchMode, Queue, ResolvedStep, ScriptStatus},
        launches::Attention,
        presence::{Home, Presence, QueuedLaunch, Waits},
        registry::TabRegistry,
        script_catalog,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DispatchOutcome {
    Reached,
    Withdrawn,
    Unreached,
}

pub(crate) enum Unstarted {
    Withdrawn,
    Unreadable,
    Gone,
    NoScript,
    NoMembers,
    PlayersFailed,
    ScriptBroken(String),
    DotnetUnavailable {
        failure: scripting::RuntimeFailure,
        step: Option<String>,
    },
    NeedsInputs(String),
    InputsUnreadable(String),
    Conflicts(BusyMembers),
}

#[derive(Clone, Debug)]
pub(crate) struct BusyMembers(Vec<BusyMember>);

#[derive(Clone, Debug)]
struct BusyMember {
    account: AccountId,
    name: String,
    work: Work,
}

#[derive(Clone, Debug)]
pub(crate) struct Work {
    script: Option<Arc<ScriptStatus>>,
    to_open: Option<QueuedLaunch>,
    pending: Option<Accepted>,
}

impl Work {
    pub(crate) fn of(
        account: &AccountId,
        presence: &Presence,
        accepted: Accepted,
        cx: &App,
    ) -> Option<Self> {
        let pending = PendingRuns::pending_before(account, accepted, cx);
        (presence.has_work() || pending.is_some()).then(|| Self {
            script: presence.live().map(|summary| summary.script.clone()),
            to_open: match presence {
                Presence::Waiting(Waits::ToOpen(launch)) => launch.clone(),
                _ => None,
            },
            pending,
        })
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        let script = match (&self.script, &other.script) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        };
        script && self.to_open == other.to_open && self.pending == other.pending
    }
}

#[cfg(test)]
impl BusyMembers {
    pub(crate) fn test(names: &[&str]) -> Self {
        let member = |name: &&str| BusyMember {
            account: AccountId::of(name),
            name: (*name).to_owned(),
            work: Work {
                script: None,
                to_open: None,
                pending: None,
            },
        };
        Self(names.iter().map(member).collect())
    }
}

impl BusyMembers {
    pub(crate) fn names(&self) -> Vec<String> {
        self.0.iter().map(|busy| busy.name.clone()).collect()
    }

    pub(crate) fn members(&self) -> impl Iterator<Item = (&AccountId, &str)> {
        self.0
            .iter()
            .map(|busy| (&busy.account, busy.name.as_str()))
    }

    fn covers(&self, now: &Self) -> bool {
        now.0.iter().all(|busy| {
            self.0
                .iter()
                .any(|seen| seen.account == busy.account && seen.work.same(&busy.work))
        })
    }
}

pub(crate) fn at_step(step: Option<String>, message: &str) -> String {
    step.map_or_else(|| message.to_owned(), |step| format!("{step}: {message}"))
}

pub(crate) enum Check {
    Schedule,
    Start,
}

#[derive(Default)]
pub(crate) struct Definitions(HashMap<PathBuf, Result<Option<Definition>, InputError>>);

impl Definitions {
    pub(crate) fn unread(&self, setup: &Setup) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        setup
            .queue
            .iter()
            .map(|step| &step.script)
            .filter(|script| !self.0.contains_key(*script) && seen.insert(*script))
            .cloned()
            .collect()
    }

    pub(crate) async fn read(
        &mut self,
        scripts: Vec<PathBuf>,
        read: fn(PathBuf, &App) -> Task<InputRead>,
        cx: &AsyncApp,
    ) {
        let reads = cx.update(|cx| {
            futures::future::join_all(scripts.iter().map(|script| read(script.clone(), cx)))
        });
        for (script, read) in scripts.into_iter().zip(reads.await) {
            self.insert(script, read);
        }
    }

    fn insert(&mut self, script: PathBuf, read: InputRead) {
        let definition = read.and_then(|read| read.inputs.map_err(InputError::invalid));
        self.0.insert(script, definition);
    }

    pub(crate) fn resolve(
        &self,
        setup: &Setup,
        check: Check,
        cx: &App,
    ) -> Result<Vec<ResolvedStep>, Unstarted> {
        if setup.queue.is_empty() {
            return Err(Unstarted::NoScript);
        }
        let mut inputs = HashMap::new();
        setup
            .queue
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let number = (setup.queue.len() > 1).then_some(index + 1);
                self.resolve_step(step, &check, &mut inputs, number, cx)
            })
            .collect()
    }

    fn resolve_step<'a>(
        &self,
        step: &'a Step,
        check: &Check,
        read: &mut HashMap<&'a Path, Option<&'a ScriptInputs>>,
        number: Option<usize>,
        cx: &'a App,
    ) -> Result<ResolvedStep, Unstarted> {
        let numbered =
            || number.map(|n| format!("Step {n} · {}", script_catalog::name(&step.script, cx)));
        let place =
            || numbered().unwrap_or_else(|| script_catalog::name(&step.script, cx).to_string());
        let detail = |message: &str| at_step(Some(place()), message);
        let definition = match self.0.get(&step.script) {
            Some(Ok(definition)) => definition,
            Some(Err(InputError::DotnetUnavailable(failure))) => {
                return Err(Unstarted::DotnetUnavailable {
                    failure: failure.clone(),
                    step: numbered(),
                });
            }
            Some(Err(InputError::Script(..))) | None => {
                return Err(Unstarted::ScriptBroken(detail(
                    "Mira couldn't read the script. Check it in Scripts.",
                )));
            }
        };
        let inputs = read
            .entry(&step.script)
            .or_insert_with(|| script_inputs::for_launch(&step.script, cx))
            .ok_or_else(|| {
                Unstarted::InputsUnreadable(detail(
                    "Mira can't open your saved script inputs. Open Scripts to fix this.",
                ))
            })?;
        let (preset, values) = match step.preset {
            Some(id) => {
                let preset = inputs.preset(id).ok_or_else(|| {
                    Unstarted::NeedsInputs(detail("Missing preset. Choose another."))
                })?;
                (Some(preset.name.as_str()), &preset.values)
            }
            None => (None, &inputs.current),
        };
        let unread_options = matches!(check, Check::Schedule) && is_skua_script(&step.script);
        let values = match (definition, preset) {
            (Some(definition), _) => definition.resolve(values).map_err(|problems| {
                let place = match preset {
                    Some(preset) => format!("{} · {preset}", place()),
                    None => place(),
                };
                Unstarted::NeedsInputs(script_inputs::describe(&place, &problems))
            })?,
            (None, Some(preset)) if !unread_options => {
                return Err(Unstarted::NeedsInputs(detail(&format!(
                    "This script has no inputs, so it can't use {preset}. Choose \"No preset\"."
                ))));
            }
            (None, _) => values.clone(),
        };
        Ok(ResolvedStep {
            script: step.script.clone(),
            values: Arc::new(values),
            preset: step.preset,
        })
    }
}

pub(crate) struct Dispatch {
    pub(crate) home: Home,
    pub(crate) grid: bool,
    pub(crate) attention: Attention,
    pub(crate) targets: Vec<Target>,
    pub(crate) mode: BatchMode,
    pub(crate) steps: Vec<ResolvedStep>,
}

#[derive(Clone, Debug)]
pub(crate) enum Conflicts {
    Ask,
    Confirmed(BusyMembers),
    Replace,
    Interrupt,
    Enqueue,
    Skip,
}

pub(crate) fn home_of(setup: &Setup) -> Home {
    if setup.launch.new_window {
        Home::Setup {
            id: setup.id(),
            name: setup.name.clone().into(),
        }
    } else {
        Home::Shared
    }
}

pub(crate) fn dispatch(
    setup: &Setup,
    steps: Vec<ResolvedStep>,
    conflicts: Conflicts,
    mut attention: Attention,
    accepted: Accepted,
    cx: &mut App,
) -> Result<Task<DispatchOutcome>, Unstarted> {
    let mut targets = AccountsStore::read(cx).named(&setup.members);
    if targets.is_empty() {
        return Err(Unstarted::NoMembers);
    }
    let presences = TabRegistry::presences(targets.iter().map(Account::id), cx);
    targets.retain(|account| !presences[&account.id()].broken());
    if targets.is_empty() {
        return Err(Unstarted::PlayersFailed);
    }
    let runs = PendingRuns::edit(cx);
    targets.retain(|account| !runs.superseded(&account.id(), accepted));
    if targets.is_empty() {
        return Ok(Task::ready(DispatchOutcome::Withdrawn));
    }
    let work = |account: &Account| {
        let id = account.id();
        Work::of(&id, &presences[&id], accepted, cx)
    };
    let mode = match conflicts {
        Conflicts::Ask | Conflicts::Confirmed(_) => {
            let busy: Vec<_> = targets
                .iter()
                .filter_map(|account| {
                    Some(BusyMember {
                        account: account.id(),
                        name: account.display_name().to_owned(),
                        work: work(account)?,
                    })
                })
                .collect();
            let busy = BusyMembers(busy);
            match conflicts {
                Conflicts::Confirmed(seen) if seen.covers(&busy) => BatchMode::Replace,
                _ if busy.0.is_empty() => BatchMode::Enqueue,
                _ => return Err(Unstarted::Conflicts(busy)),
            }
        }
        Conflicts::Skip => {
            targets.retain(|account| work(account).is_none());
            BatchMode::Enqueue
        }
        Conflicts::Enqueue => BatchMode::Enqueue,
        Conflicts::Replace => BatchMode::Replace,
        Conflicts::Interrupt => BatchMode::Interrupt,
    };
    let runs = PendingRuns::edit(cx);
    if mode == BatchMode::Replace {
        targets.retain(|account| !runs.superseded_replace(&account.id(), accepted));
        if targets.is_empty() {
            return Ok(Task::ready(DispatchOutcome::Withdrawn));
        }
        // A schedule can finish checking the setup before an earlier manual start.
        // Replace its jobs, but keep the request to show this setup's window.
        if attention == Attention::Background
            && targets
                .iter()
                .any(|account| runs.requested_in_front(&account.id(), setup.id(), accepted))
        {
            attention = Attention::Front;
        }
    }
    let targets = targets
        .into_iter()
        .map(|account| {
            let id = account.id();
            let run = match mode {
                BatchMode::Replace => runs.start_accepted(&id, accepted),
                BatchMode::Enqueue | BatchMode::Interrupt => runs.append_accepted(&id, accepted),
            };
            Target::running(account, run, Queue::of_steps(mode, &steps))
        })
        .collect();
    let dispatch = Dispatch {
        home: home_of(setup),
        grid: setup.launch.grid,
        attention,
        targets,
        mode,
        steps,
    };
    Ok(TabRegistry::dispatch_setup(dispatch, cx))
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct StoppableMembers {
    pub(crate) running: Vec<AccountId>,
    pub(crate) waiting: Vec<AccountId>,
}

impl StoppableMembers {
    pub(crate) fn is_empty(&self) -> bool {
        self.running.is_empty() && self.waiting.is_empty()
    }

    pub(crate) fn all(&self) -> Vec<AccountId> {
        self.running.iter().chain(&self.waiting).cloned().collect()
    }
}

pub(crate) fn waits(account: &AccountId, presence: &Presence, cx: &App) -> bool {
    presence.queued().is_some() || PendingRuns::pending_script(account, cx).is_some()
}

pub(crate) fn can_stop(account: &AccountId, presence: &Presence, cx: &App) -> bool {
    presence.running_or_queued().is_some() || PendingRuns::pending_script(account, cx).is_some()
}

pub(crate) fn stoppable<'a>(
    presences: impl IntoIterator<Item = (AccountId, &'a Presence)>,
    cx: &App,
) -> StoppableMembers {
    let mut found = StoppableMembers::default();
    for (id, presence) in presences {
        if presence.running().is_some() {
            found.running.push(id);
        } else if waits(&id, presence, cx) {
            found.waiting.push(id);
        }
    }
    found
}

#[cfg(test)]
mod tests;
