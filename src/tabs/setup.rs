use std::{collections::HashMap, path::PathBuf, sync::Arc};

use gpui::{App, Task};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        setups::{Setup, Step},
    },
    packages::is_skua_script,
    script_inputs::{self, Definition},
    scripting,
    tabs::{
        access::{PendingRun, PendingRuns},
        inspector::{InputError, InputRead},
        jobs::{BatchMode, ResolvedStep},
        launches::Attention,
        presence::{Home, Presence},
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
    PlayersFailed,
    ScriptBroken(String),
    DotnetUnavailable(scripting::RuntimeFailure),
    NeedsInputs(String),
    InputsUnreadable(String),
    Conflicts(Vec<String>),
}

pub(crate) enum Check {
    Schedule,
    Start,
}

#[derive(Default)]
pub(crate) struct Definitions(HashMap<PathBuf, Result<Option<Definition>, InputError>>);

impl Definitions {
    pub(crate) fn next(&self, setup: &Setup) -> Option<PathBuf> {
        setup
            .queue
            .iter()
            .map(|step| &step.script)
            .find(|script| !self.0.contains_key(*script))
            .cloned()
    }

    pub(crate) fn insert(&mut self, script: PathBuf, read: InputRead) {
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
        setup
            .queue
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let detail = |message: &str| {
                    let name = script_catalog::name(&step.script, cx);
                    if setup.queue.len() > 1 {
                        format!("Step {} · {name} — {message}", index + 1)
                    } else {
                        format!("{name} — {message}")
                    }
                };
                self.resolve_step(step, &check, detail, cx)
            })
            .collect()
    }

    fn resolve_step(
        &self,
        step: &Step,
        check: &Check,
        detail: impl Fn(&str) -> String,
        cx: &App,
    ) -> Result<ResolvedStep, Unstarted> {
        let definition = match self.0.get(&step.script) {
            Some(Ok(definition)) => definition,
            Some(Err(InputError::DotnetUnavailable(failure))) => {
                return Err(Unstarted::DotnetUnavailable(failure.clone()));
            }
            Some(Err(InputError::Script(..))) | None => {
                return Err(Unstarted::ScriptBroken(detail(
                    "Check the script for errors in Scripts.",
                )));
            }
        };
        let inputs = script_inputs::for_launch(&step.script, cx).ok_or_else(|| {
            Unstarted::InputsUnreadable(detail(
                "Saved inputs couldn’t be read. Open Scripts to recover them.",
            ))
        })?;
        let (label, values) = match step.preset {
            Some(id) => {
                let preset = inputs.preset(id).ok_or_else(|| {
                    Unstarted::NeedsInputs(detail("Preset missing. Choose another preset."))
                })?;
                (preset.name.as_str(), &preset.values)
            }
            None => ("Current inputs", &inputs.current),
        };
        let unread_options = matches!(check, Check::Schedule) && is_skua_script(&step.script);
        let values = match definition {
            Some(definition) => definition.resolve(values).map_err(|problems| {
                Unstarted::NeedsInputs(detail(&script_inputs::describe(label, &problems)))
            })?,
            None if step.preset.is_some() && !unread_options => {
                return Err(Unstarted::NeedsInputs(detail(&format!(
                    "“{label}” needs a script with inputs."
                ))));
            }
            None => values.clone(),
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
    pub(crate) targets: Vec<Account>,
    pub(crate) mode: BatchMode,
    pub(crate) steps: Vec<ResolvedStep>,
    pub(crate) pending: HashMap<AccountId, PendingRun>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Conflicts {
    Ask,
    Replace,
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
    attention: Attention,
    cx: &mut App,
) -> Result<Task<DispatchOutcome>, Unstarted> {
    let members = AccountsStore::read(cx).named(&setup.members);
    let presences = TabRegistry::presences(members.iter().map(Account::id), cx);
    if !presences.is_empty() && presences.values().all(Presence::broken) {
        return Err(Unstarted::PlayersFailed);
    }
    let mut targets = members;
    targets.retain(|account| !presences[&account.id()].broken());
    let busy = |account: &Account| {
        let id = account.id();
        presences[&id].has_work() || PendingRuns::pending(&id, cx)
    };
    let mode = match conflicts {
        Conflicts::Ask => {
            let names: Vec<_> = targets
                .iter()
                .filter(|account| busy(account))
                .map(|account| account.name.clone())
                .collect();
            if !names.is_empty() {
                return Err(Unstarted::Conflicts(names));
            }
            BatchMode::Enqueue
        }
        Conflicts::Skip => {
            targets.retain(|account| !busy(account));
            BatchMode::Enqueue
        }
        Conflicts::Enqueue => BatchMode::Enqueue,
        Conflicts::Replace => BatchMode::Replace,
    };
    let runs = PendingRuns::edit(cx);
    let pending = targets
        .iter()
        .map(|account| {
            let id = account.id();
            let run = match mode {
                BatchMode::Replace => runs.start(&id),
                BatchMode::Enqueue => runs.append(&id),
            };
            (id, run)
        })
        .collect();
    let dispatch = Dispatch {
        home: home_of(setup),
        grid: setup.launch.grid,
        attention,
        targets,
        mode,
        steps,
        pending,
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

pub(crate) fn stoppable<'a>(
    presences: impl IntoIterator<Item = (AccountId, &'a Presence)>,
) -> StoppableMembers {
    let mut found = StoppableMembers::default();
    for (id, presence) in presences {
        if presence.running().is_some() {
            found.running.push(id);
        } else if presence.queued().is_some() {
            found.waiting.push(id);
        }
    }
    found
}

#[cfg(test)]
mod tests;
