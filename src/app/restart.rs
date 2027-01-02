use std::{collections::HashSet, path::Path};

use gpui::{App, Task};

use crate::{
    accounts::AccountsStore,
    fleet,
    schedules::{Due, ScheduleDriver},
    settings::{self, Start},
    tabs::{
        access::{Accepted, PendingRuns, Target},
        launches::Attention,
        registry::TabRegistry,
        resume::{RestoredWork, ResumeFile, SavedPlan},
        setup::DispatchOutcome,
    },
    windows::{self, LaunchNotice},
};

#[must_use]
pub(super) struct Restart(Vec<Target>);

impl Restart {
    pub(super) fn prepare(data: &Path, schedules: ScheduleDriver, cx: &mut App) -> Self {
        let claimed = ResumeFile::claim(data);
        TabRegistry::mark_resume_ready(cx);
        let plans = match claimed {
            _ if !settings::restart_scripts_at_launch(cx) => Vec::new(),
            Ok(file) => file.map_or_else(Vec::new, |file| file.accounts),
            Err(error) => {
                tracing::warn!(%error, "couldn't read the scripts to restart");
                LaunchNotice::failed(
                    "Couldn't restart your scripts",
                    Some("Mira couldn't read the saved list of scripts to restart."),
                    cx,
                );
                Vec::new()
            }
        };
        if plans.is_empty() {
            schedules.start(fleet::commands::start_scheduled, cx);
            return Self(Vec::new());
        }
        let accepted = PendingRuns::edit(cx).accept();
        let mut targets = Vec::new();
        schedules.start_reporting(
            fleet::commands::start_scheduled,
            |due, cx| targets = choose(plans, accepted, due, cx),
            cx,
        );
        Self(targets)
    }

    pub(super) fn open(self, cx: &mut App) -> Task<bool> {
        let Self(targets) = self;
        if targets.is_empty() {
            return windows::open_initial_window(cx);
        }
        match settings::start(cx) {
            Start::Client => {
                let restored = restore(targets, Attention::Front, cx);
                cx.spawn(async move |cx| match restored.await {
                    DispatchOutcome::Reached => true,
                    DispatchOutcome::Withdrawn => cx.update(windows::open_initial_window).await,
                    DispatchOutcome::Unreached => false,
                })
            }
            Start::Manager => {
                let opening = windows::open_manager(cx);
                restore(targets, Attention::Background, cx).detach();
                cx.spawn(async move |_| opening.await.is_some())
            }
        }
    }
}

fn restore(targets: Vec<Target>, attention: Attention, cx: &mut App) -> Task<DispatchOutcome> {
    let restored = TabRegistry::restore_accounts(targets, attention, cx);
    cx.spawn(async move |cx| {
        let outcome = restored.await;
        if outcome == DispatchOutcome::Withdrawn {
            cx.update(LaunchNotice::dismiss);
        }
        outcome
    })
}

fn choose(
    plans: Vec<SavedPlan>,
    accepted: Accepted,
    due: Option<&[Due]>,
    cx: &mut App,
) -> Vec<Target> {
    let Some(due) = due else {
        tracing::warn!("didn't restart scripts: accounts, inputs or schedules couldn't be read");
        LaunchNotice::failed(
            "Couldn't restart your scripts",
            Some("Mira couldn't read your accounts, saved inputs, or schedules."),
            cx,
        );
        return Vec::new();
    };
    let library = AccountsStore::read(cx);
    let scheduled: HashSet<_> = due
        .iter()
        .filter_map(|due| library.setup(due.setup))
        .flat_map(|setup| setup.members.iter().cloned())
        .collect();
    let (mut outranked, mut removed, mut incomplete) = (0, 0, 0);
    let mut eligible = Vec::new();
    for plan in plans {
        let Some(account) = library.account(&plan.account) else {
            removed += 1;
            continue;
        };
        if !account.has_credentials() {
            incomplete += 1;
            continue;
        }
        if scheduled.contains(&plan.account) {
            outranked += 1;
            continue;
        }
        eligible.push((account.clone(), plan));
    }
    let mut targets = Vec::new();
    let mut restarted = HashSet::new();
    let runs = PendingRuns::edit(cx);
    for (account, plan) in eligible {
        let run = runs.start_accepted(&plan.account, accepted);
        let work = RestoredWork::from(plan);
        restarted.extend(work.jobs().map(|(id, _)| id));
        targets.push(Target::restoring(account, run, work));
    }
    tracing::info!(
        restarting = targets.len(),
        outranked,
        removed,
        incomplete,
        "restarting scripts"
    );
    let skipped = [
        (outranked == 1).then(|| "A scheduled run took priority on 1 account.".to_owned()),
        (outranked > 1).then(|| format!("Scheduled runs took priority on {outranked} accounts.")),
        (removed == 1).then(|| "1 account is no longer saved.".to_owned()),
        (removed > 1).then(|| format!("{removed} accounts are no longer saved.")),
        (incomplete == 1).then(|| "1 account is missing a saved username or password.".to_owned()),
        (incomplete > 1)
            .then(|| format!("{incomplete} accounts are missing a saved username or password.")),
    ];
    let skipped: Vec<_> = skipped.into_iter().flatten().collect();
    let skipped = (!skipped.is_empty()).then(|| skipped.join(" "));
    LaunchNotice::restarting(targets.len(), restarted, skipped, cx);
    targets
}

#[cfg(test)]
mod tests;
