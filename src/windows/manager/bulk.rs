use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    Theme, h_flex,
    primitives::{
        Align, Button, Dialog, DropdownMenu, Icon, MenuItem, button::Variant, icon, small_icon,
    },
    theme::tabular,
};

use super::{
    Manager, PickServer, Scope, Topic, UNAVAILABLE,
    account::{Action, PICKER_WIDTH},
    blocker::{ServerList, change_server, server_of},
    overview::small,
    plural,
    run::RunRequest,
    shared, tab_of,
    view::{Items, server_items, targets_item},
    with,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::SetupId},
    fleet::{
        commands::{self, TabRefusal},
        servers::ServerDirectory,
        view::FleetSnapshot,
    },
    tabs::{
        access::{PendingRuns, TabSummary},
        launches::Attention,
        presence::Presence,
        setup::{DispatchOutcome, can_stop},
    },
    windows::redacted,
};

const ICONS_FROM: Pixels = px(640.0);
const MORE_WIDTH: Pixels = px(200.0);

const OFFERED: [Action; 6] = [
    Action::LogIn,
    Action::Run,
    Action::Stop,
    Action::Restart,
    Action::Server,
    Action::Close,
];

pub(super) type Refused = Vec<(Account, &'static str)>;

#[derive(Clone)]
pub(super) struct Seen {
    pub(super) account: Account,
    script: Option<PathBuf>,
    run_coming: bool,
    pub(super) cancel_launch: bool,
    pub(super) open: bool,
}

impl Seen {
    pub(super) fn now(
        account: Account,
        presences: &HashMap<AccountId, Presence>,
        cx: &App,
    ) -> Self {
        let id = account.id();
        let presence = presences.get(&id);
        Self {
            account,
            open: presence.and_then(Presence::live).is_some(),
            script: presence
                .and_then(Presence::running_or_queued)
                .map(Path::to_path_buf),
            cancel_launch: false,
            run_coming: PendingRuns::pending_script(&id, cx).is_some(),
        }
    }

    fn changed(&self, presence: &Presence) -> bool {
        let now = presence.running_or_queued();
        (self.cancel_launch && !presence.waiting_to_open())
            || (now.is_some() && now != self.script.as_deref() && !self.run_coming)
    }

    pub(super) fn split_changed(
        seen: Vec<Self>,
        presences: &HashMap<AccountId, Presence>,
    ) -> (Vec<Account>, Refused) {
        let (changed, same): (Vec<Self>, Vec<Self>) = seen.into_iter().partition(|seen| {
            let presence = presences.get(&seen.account.id());
            presence.is_some_and(|presence| seen.changed(presence))
        });
        let refused = |seen: Self| (seen.account, TabRefusal::Stale.message());
        (
            same.into_iter().map(|seen| seen.account).collect(),
            changed.into_iter().map(refused).collect(),
        )
    }
}

pub(super) struct Moving {
    pub(super) open: bool,
    accounts: Vec<AccountId>,
    picks: HashSet<AccountId>,
}

struct Picked<'a> {
    account: &'a Account,
    id: AccountId,
    presence: &'a Presence,
    tab: Option<&'a TabSummary>,
}

impl<'a> Picked<'a> {
    fn all(accounts: &'a [Account], fleet: &'a FleetSnapshot) -> Vec<Self> {
        let picked = accounts.iter().map(|account| {
            let id = account.id();
            Self {
                presence: fleet.presence(&id).unwrap_or(&Presence::Closed(None)),
                tab: tab_of(fleet, &id),
                account,
                id,
            }
        });
        picked.collect()
    }

    fn takes(&self, action: Action, cx: &App) -> bool {
        let applies = |action: Action| action.applies(&self.id, self.presence, self.tab, cx);
        match action {
            Action::LogIn => applies(action) || applies(Action::Launch),
            Action::Close => applies(action) || applies(Action::CancelLaunch),
            Action::Stop => can_stop(&self.id, self.presence, cx),
            _ => applies(action),
        }
    }
}

impl Manager {
    fn act_on_picked(
        &mut self,
        action: Action,
        picked: &[Account],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fleet = self.fleet.read(cx).snapshot().clone();
        let able: Vec<Account> = Picked::all(picked, &fleet)
            .into_iter()
            .filter(|picked| picked.takes(action, cx))
            .map(|picked| picked.account.clone())
            .collect();
        let picks = picked.iter().map(Account::id).collect();
        match action {
            Action::Launch | Action::LogIn => self.log_in(able, picks, cx),
            Action::Run => {
                let ids = able.iter().map(Account::id).collect();
                self.open_run(RunRequest::Accounts(ids), window, cx)
            }
            Action::Stop => self.stop(able, picks, cx),
            Action::Restart => self.restart(able, picks, cx),
            Action::Server => {
                let accounts = able.iter().map(Account::id).collect();
                self.move_servers(accounts, picks, cx)
            }
            Action::Close | Action::CancelLaunch => self.close(able, picks, cx),
            Action::Show => {}
        }
    }

    pub(super) fn move_servers(
        &mut self,
        accounts: Vec<AccountId>,
        picks: HashSet<AccountId>,
        cx: &mut Context<Self>,
    ) {
        self.check_stale_servers(cx);
        self.moving = Some(Moving {
            open: true,
            accounts,
            picks,
        });
        cx.notify();
    }

    fn log_in(&mut self, targets: Vec<Account>, picks: HashSet<AccountId>, cx: &mut Context<Self>) {
        let sent = commands::launch_accounts(targets, Attention::Front, cx);
        self.settle(Topic::Actions);
        cx.spawn(async move |this, cx| {
            let reached = sent.await != DispatchOutcome::Unreached;
            let _ = this.update(cx, |this, cx| {
                if reached {
                    this.untick(picks, &[], cx);
                } else {
                    this.refuse(UNAVAILABLE, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn untick(
        &mut self,
        picks: HashSet<AccountId>,
        refused: &[(Account, &'static str)],
        cx: &mut Context<Self>,
    ) {
        let kept: HashSet<AccountId> = refused.iter().map(|(account, _)| account.id()).collect();
        self.checked
            .retain(|id| !picks.contains(id) || kept.contains(id));
        cx.notify();
    }

    fn move_to(&mut self, server: String, cx: &mut Context<Self>) {
        let Some(moving) = self.moving.as_mut().filter(|moving| moving.open) else {
            return;
        };
        moving.open = false;
        let picks = moving.picks.clone();
        let accounts = AccountsStore::read(cx).named(&moving.accounts);
        let fleet = self.fleet.read(cx).snapshot().clone();
        let refused = accounts
            .into_iter()
            .filter_map(|account| {
                let on = |here: SharedString| here.eq_ignore_ascii_case(&server);
                let done = match tab_of(&fleet, &account.id()) {
                    Some(tab) if server_of(tab).is_some_and(on) => Ok(()),
                    Some(tab) => change_server(tab.id.number(), server.clone(), cx),
                    None => Err(TabRefusal::Gone.message()),
                };
                done.err().map(|why| (account, why))
            })
            .collect();
        self.answered("change server on", picks, refused, cx);
    }

    fn stop_moving(&mut self, cx: &mut Context<Self>) {
        if let Some(moving) = &mut self.moving {
            moving.open = false;
            cx.notify();
        }
    }

    pub(super) fn server_mover(
        &self,
        moving: &Moving,
        fleet: &FleetSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let store = AccountsStore::read(cx);
        let here: Vec<_> = moving
            .accounts
            .iter()
            .filter(|id| store.account(id).is_some())
            .map(|id| tab_of(fleet, id).and_then(server_of))
            .collect();
        let choose = with(cx, Self::move_to);
        let close = with(cx, |this, (), cx| this.stop_moving(cx));
        Dialog::new(
            "server-mover",
            moving.open,
            format!("Change server on {}", plural(here.len(), "account")),
        )
        .width(PICKER_WIDTH)
        .body(ServerList::new("move", here, choose))
        .on_close(move |window, cx| close((), window, cx))
    }

    pub(super) fn selection_bar(
        &self,
        theme: &Theme,
        picked: Vec<Account>,
        fleet: &FleetSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let pane = window.viewport_size().width - self.sidebar_width(theme, cx);
        let picked: Rc<[Account]> = picked.into();
        let states = Picked::all(&picked, fleet);
        let actions: Vec<Button> = OFFERED
            .into_iter()
            .filter(|action| states.iter().any(|picked| picked.takes(*action, cx)))
            .map(|action| {
                let label = match action {
                    Action::Close
                        if !states.iter().any(|picked| picked.presence.live().is_some()) =>
                    {
                        "Cancel launch"
                    }
                    Action::Close => "Close",
                    action => action.label(),
                };
                let picked = picked.clone();
                Button::new(SharedString::from(format!("picked-{label}")), label)
                    .variant(Variant::Ghost)
                    .when(pane >= ICONS_FROM, |button| {
                        button.start_slot(icon(action.icon(), theme.popover_foreground))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act_on_picked(action, &picked, window, cx)
                    }))
            })
            .collect();
        h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .justify_center()
            .px(layout.space(2.0))
            .pt(layout.space(6.0))
            .pb(layout.space(3.0))
            .bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(theme.background.opacity(0.0), 0.0),
                gpui::linear_color_stop(theme.background, 0.45),
            ))
            .child(
                theme
                    .floating_bar()
                    .id("selection-bar")
                    .debug_selector(|| "selection-bar".into())
                    .occlude()
                    .role(Role::Toolbar)
                    .aria_label("Selected accounts")
                    .max_w_full()
                    .child(
                        div()
                            .pr(layout.space(1.0))
                            .text_size(small(theme))
                            .text_color(theme.muted_foreground)
                            .font_features(tabular())
                            .whitespace_nowrap()
                            .child(format!("{} selected", picked.len())),
                    )
                    .children(actions)
                    .child(self.picked_more(theme, picked, cx)),
            )
    }

    fn picked_more(
        &self,
        theme: &Theme,
        picked: Rc<[Account]>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        let ids: HashSet<AccountId> = picked.iter().map(Account::id).collect();
        let current = shared(&picked, |account| &account.server);
        let servers = ServerDirectory::servers(cx).to_vec();
        let manager = this.clone();
        let server_items: Items = Rc::new(move |_, cx| {
            let manager = manager.clone();
            let ids = ids.clone();
            let pick: PickServer = Rc::new(move |server, _, cx| {
                manager
                    .update(cx, |manager, cx| {
                        manager.set_servers(ids.clone(), server, cx)
                    })
                    .ok();
            });
            server_items(&servers, current.as_ref().map(Option::as_deref), &pick, cx)
        });
        let setups: Option<Vec<(SetupId, SharedString)>> =
            (self.page.scope() == Scope::All).then(|| {
                let named = AccountsStore::read(cx).setups().iter().map(|setup| {
                    let name = redacted::setup(setup.id(), setup.name.clone(), cx);
                    (setup.id(), name)
                });
                named.collect()
            });
        let add_items = move |setups: &[(SetupId, SharedString)]| {
            let mut items: Vec<MenuItem> = setups
                .iter()
                .map(|(id, name)| {
                    let id = *id;
                    targets_item(
                        &this,
                        &picked,
                        name.clone(),
                        move |manager, targets, _, cx| manager.add_to_setup(id, targets, cx),
                    )
                })
                .collect();
            if !items.is_empty() {
                items.push(MenuItem::separator());
            }
            items.push(targets_item(
                &this,
                &picked,
                "New setup",
                |manager, targets, window, cx| manager.new_setup_from(targets, window, cx),
            ));
            items
        };
        DropdownMenu::new("picked-more")
            .width(MORE_WIDTH)
            .align(Align::End)
            .trigger(
                Button::new("picked-more-trigger", "More")
                    .variant(Variant::Ghost)
                    .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)),
            )
            .items(move |window, cx| {
                let login = MenuItem::submenu("Login server", server_items(window, cx));
                let add = setups
                    .as_deref()
                    .map(|setups| MenuItem::submenu("Add to setup", add_items(setups)));
                [login].into_iter().chain(add).collect()
            })
            .into_any_element()
    }
}
