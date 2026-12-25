use std::{cell::RefCell, sync::Arc};

use gpui::{App, Div, Global, ParentElement as _, SharedString, Styled as _, div};
use mira_ui::{ActiveTheme as _, StyledExt as _};

use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::SetupId},
    fleet::view::{FleetSnapshot, SetupView},
    redact::{self, Redactor},
    settings,
    tabs::{
        jobs::ScriptPhase,
        presence::{Home, Presence, Summary, Waits},
        registry::TabPlayer,
        script::QueuedJobSummary,
    },
};

const HIDDEN: &str = "Hidden while Redact is on";
const HIDDEN_VALUE: &str = "Hidden";

#[derive(Default)]
struct Store {
    seeded: bool,
    redactor: Redactor,
}

struct RedactorStore(RefCell<Store>);

impl Global for RedactorStore {}

pub(crate) fn init(cx: &mut App) {
    if !cx.has_global::<RedactorStore>() {
        cx.set_global(RedactorStore(RefCell::new(Store::default())));
    }
}

fn seed(cx: &App) -> Option<Redactor> {
    let store = cx.try_global::<AccountsStore>()?;
    Some(Redactor::seeded(
        store.accounts().iter().map(Account::id),
        store.setups().iter().map(|setup| setup.id()),
    ))
}

fn named<T>(cx: &App, name: impl FnOnce(&mut Redactor) -> T) -> T {
    if let Some(store) = cx.try_global::<RedactorStore>() {
        let mut guard = store.0.borrow_mut();
        if !guard.seeded
            && let Some(accounts) = cx.try_global::<AccountsStore>()
        {
            for account in accounts.accounts() {
                guard.redactor.account(&account.id());
            }
            for setup in accounts.setups() {
                guard.redactor.setup(setup.id());
            }
            guard.seeded = true;
        }
        return name(&mut guard.redactor);
    }
    let mut fallback = seed(cx).unwrap_or_default();
    name(&mut fallback)
}

pub(crate) fn on(cx: &App) -> bool {
    settings::redact(cx)
}

pub(crate) fn hidden(cx: &App) -> Div {
    muted(HIDDEN, cx)
}

pub(crate) fn hidden_value(cx: &App) -> Div {
    muted(HIDDEN_VALUE, cx)
}

fn muted(text: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .text_body(theme.typography)
        .text_color(theme.muted_foreground)
        .child(text)
}

pub(crate) fn account_name(
    id: &AccountId,
    name: impl Into<SharedString>,
    cx: &App,
) -> SharedString {
    if on(cx) {
        named(cx, |names| names.account(id)).into()
    } else {
        name.into()
    }
}

pub(crate) fn account(account: &Account, cx: &App) -> SharedString {
    account_name(&account.id(), account.name.clone(), cx)
}

pub(crate) fn tab(tab: &impl TabPlayer, cx: &App) -> SharedString {
    if on(cx) {
        named(cx, |names| {
            names.tab(tab.tab_id(), tab.account_id().as_ref())
        })
        .into()
    } else {
        tab.title()
    }
}

pub(crate) fn setup(id: SetupId, name: impl Into<SharedString>, cx: &App) -> SharedString {
    if on(cx) {
        named(cx, |names| names.setup(id)).into()
    } else {
        name.into()
    }
}

pub(crate) fn home(home: &Home, cx: &App) -> SharedString {
    match home {
        Home::Setup { id, name } => setup(*id, name.clone(), cx),
        Home::Shared => home.title(),
    }
}

fn redact_phase(phase: &mut ScriptPhase) {
    if let ScriptPhase::Failed(message) = phase {
        *message = HIDDEN.into();
    }
}

pub(crate) fn summary(mut summary: Summary, cx: &App) -> Summary {
    if on(cx) {
        if let Some(place) = &mut summary.place {
            place.area = place
                .area
                .take()
                .map(|area| redact::map_name(&area).to_owned().into());
        }
        summary.activity = None;
        if summary
            .script
            .shown
            .as_ref()
            .is_some_and(|shown| matches!(shown.phase, ScriptPhase::Failed(_)))
            && let Some(shown) = &mut Arc::make_mut(&mut summary.script).shown
        {
            redact_phase(&mut shown.phase);
        }
    }
    summary
}

pub(crate) fn presence(presence: Presence, cx: &App) -> Presence {
    match presence {
        Presence::Open(open) => Presence::Open(summary(open, cx)),
        Presence::Waiting(Waits::ToLogIn(open)) => {
            Presence::Waiting(Waits::ToLogIn(summary(open, cx)))
        }
        Presence::Unopened(_) if on(cx) => Presence::Unopened(HIDDEN.into()),
        Presence::Closed(Some(mut last)) if on(cx) => {
            redact_phase(&mut last.shown.phase);
            Presence::Closed(Some(last))
        }
        other => other,
    }
}

pub(crate) fn fleet(fleet: &Arc<FleetSnapshot>, cx: &App) -> Arc<FleetSnapshot> {
    if !on(cx) {
        return fleet.clone();
    }
    let accounts = fleet.accounts.iter();
    let tabs = fleet.tabs.iter().cloned();
    let setups = fleet.setups.iter().cloned();
    Arc::new(FleetSnapshot {
        accounts: accounts
            .map(|(id, shown)| (id.clone(), presence(shown.clone(), cx)))
            .collect(),
        tabs: tabs
            .map(|mut tab| {
                tab.title = named(cx, |names| names.tab(tab.id, tab.account.as_ref())).into();
                tab.setup = None;
                tab.status = summary(tab.status, cx);
                let failed = |job: &QueuedJobSummary| matches!(job.phase, ScriptPhase::Failed(_));
                if tab.queue.iter().any(failed) {
                    let jobs = Arc::make_mut(&mut tab.queue);
                    jobs.iter_mut().for_each(|job| redact_phase(&mut job.phase));
                }
                tab
            })
            .collect(),
        setups: setups
            .map(|mut view: SetupView| {
                view.setup.name = setup(view.setup.id(), view.setup.name, cx).into();
                view
            })
            .collect(),
        accounts_revision: fleet.accounts_revision,
        timed: fleet.timed,
    })
}
