use std::path::Path;

use super::{super::Notice, snapshots::opening, *};
use crate::{fleet::servers::ServerDirectory, net::Server, windows::manager::run::RunRequest};

type Act = fn(Cast, &mut Manager, &mut Window, &mut Context<Manager>);

#[derive(Clone, Copy)]
struct Cast {
    tag: &'static str,
    room: &'static str,
}

const CANARY: Cast = Cast {
    tag: "Canary",
    room: "4242",
};
const ZEPHYR: Cast = Cast {
    tag: "Mighty Zephyr",
    room: "98765",
};

impl Cast {
    fn name(self, number: usize) -> String {
        format!("{} {number}", self.tag)
    }

    fn username(self, number: usize) -> String {
        self.name(number).replace(' ', "").to_lowercase()
    }

    fn id(self, number: usize) -> AccountId {
        AccountId::of(&self.username(number))
    }

    fn account(self, number: usize, cx: &gpui::App) -> Account {
        AccountsStore::read(cx)
            .account(&self.id(number))
            .unwrap()
            .clone()
    }

    fn summary(self, login: Login, script: Option<ScriptState>) -> Summary {
        Summary {
            place: Some(Place {
                server: Some("Artix".into()),
                area: Some(format!("battleon-{}", self.room).into()),
                cell: Some("Enter".into()),
            }),
            activity: Some(format!("Helping {}", self.tag).into()),
            ..Summary::test(login, script)
        }
    }

    fn install(self, dir: &Path, cx: &mut gpui::App) {
        let saved: Vec<_> = (1..=6)
            .map(|number| {
                serde_json::json!({
                    "name": self.name(number),
                    "username": self.username(number),
                    "password": "saved",
                    "server": "Twig",
                })
            })
            .collect();
        let saved = serde_json::json!({ "version": 2, "accounts": saved, "setups": [] });
        std::fs::write(dir.join("accounts.json"), saved.to_string()).unwrap();
        let setup = |number: u32, name: &str, members: &[usize], file: &str| {
            let members = members.iter().map(|member| self.id(*member)).collect();
            Setup::new(
                format!("{} {name}", self.tag),
                members,
                vec![Step::of(script(file))],
            )
            .with_id(SetupId::numbered(number.into()))
        };
        crate::accounts::write_setups(
            dir,
            vec![
                setup(1, "dailies", &[1, 2, 5], "daily.ts"),
                setup(2, "farm", &[1], "warlord.ts"),
            ],
        );
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("inputs"), cx);
        crate::accounts::install_from(dir, cx);
        account_settings::init(dir.join("characters"), cx);
        init_schedules(dir, fixed_now, cx);
        supply_catalog(cx);
        cx.set_global(ServerDirectory::sample(vec![
            Server::sample("Artix", 1840, 2000, 42),
            Server::sample("Twig", 310, 2000, 51),
        ]));

        let failed = || {
            let error = ScriptPhase::Failed(format!("{} left the room", self.tag).into());
            ended("daily.ts", error, Instant::now() - Duration::from_secs(60))
        };
        let running = ended(
            "daily.ts",
            ScriptPhase::Running,
            Instant::now() - Duration::from_secs(14 * 60),
        );
        let playing = Presence::Open(self.summary(Login::Online, Some(running)));
        let choosing = Presence::Open(self.summary(Login::ChooseServer, None));
        let stuck = Presence::Open(self.summary(Login::Online, Some(failed())));
        let mut first = tab_for(&self.username(1), &playing);
        first.waiting_jobs = Arc::from([waiting_job(0, "hunt.ts")]);
        Arc::make_mut(&mut first.status.script).waiting = 1;
        let tabs = vec![
            first,
            tab_for(&self.username(2), &choosing),
            tab_for(&self.username(5), &stuck),
        ];
        let waiting = Presence::Waiting(Waits::ToLogIn(self.summary(Login::Joining, None)));
        supply(
            HashMap::from([
                (self.id(1), playing),
                (self.id(2), choosing),
                (self.id(3), waiting),
                (self.id(4), Presence::Closed(Some(failed()))),
                (self.id(5), stuck),
                (
                    self.id(6),
                    Presence::Unopened(format!("{} can't name a folder", self.username(6)).into()),
                ),
            ]),
            cx,
        );
        TabRegistry::supply_tabs(tabs, cx);
    }
}

const SCENES: &[(&str, Act)] = &[
    ("overview", |_, _, _, _| {}),
    ("needs-you", |_, manager, _, cx| {
        manager.set_filter(Some(Standing::NeedsYou), cx)
    }),
    ("selected", |cast, manager, _, _| {
        manager.checked.extend([1, 3].map(|number| cast.id(number)));
    }),
    ("setup", |_, manager, _, cx| {
        manager.open_scope(Scope::Setup(SetupId::numbered(1)), cx)
    }),
    ("playing", |cast, manager, _, cx| {
        manager.open_scope(Scope::Setup(SetupId::numbered(1)), cx);
        manager.open_page(cast.id(1), cx)
    }),
    ("choosing-a-server", |cast, manager, _, cx| {
        manager.open_page(cast.id(2), cx)
    }),
    ("waiting-to-log-in", |cast, manager, _, cx| {
        manager.open_page(cast.id(3), cx)
    }),
    ("closed", |cast, manager, _, cx| {
        manager.open_page(cast.id(4), cx)
    }),
    ("failed", |cast, manager, _, cx| {
        manager.open_page(cast.id(5), cx)
    }),
    ("unopened", |cast, manager, _, cx| {
        manager.open_page(cast.id(6), cx)
    }),
    ("switching-server", |cast, manager, _, cx| {
        manager.move_servers(vec![cast.id(1)], HashSet::new(), cx)
    }),
    ("search", |_, manager, window, cx| {
        manager.open_search(window, cx)
    }),
    ("run", |cast, manager, window, cx| {
        manager.open_run(RunRequest::All { shown: Vec::new() }, window, cx);
        manager.pick_targets([1, 2, 3, 4].map(|number| cast.id(number)).into(), cx)
    }),
    ("run-one", |cast, manager, window, cx| {
        manager.open_run(RunRequest::Account(cast.id(1)), window, cx)
    }),
    ("stop", |cast, manager, _, cx| {
        manager.stop(vec![cast.account(1, cx)], HashSet::new(), cx)
    }),
    ("stop-setup", |_, manager, _, cx| {
        manager.open_scope(Scope::Setup(SetupId::numbered(1)), cx);
        manager.stop_setup(cx)
    }),
    ("start", |cast, manager, _, cx| {
        let names = [1, 2].map(|number| cast.username(number));
        let ask = Ask::Start {
            setup: SetupId::numbered(1),
            name: format!("{} dailies", cast.tag),
            busy: BusyMembers::test(&names.each_ref().map(String::as_str)),
        };
        manager.ask(ask, cx)
    }),
    ("replace", |cast, manager, _, cx| {
        manager.run_now(
            vec![cast.id(1)],
            script("hunt.ts"),
            Some(Default::default()),
            &Default::default(),
            Default::default(),
            cx,
        )
    }),
    ("close", |cast, manager, _, cx| {
        manager.close(vec![cast.account(1, cx)], HashSet::new(), cx)
    }),
    ("remove", |cast, manager, _, cx| {
        let account = cast.account(1, cx);
        manager.ask(Ask::Remove { account }, cx)
    }),
    ("skip", |cast, manager, _, cx| {
        let ask = Ask::Skip {
            tab: 1,
            revision: 0,
            account: cast.account(1, cx),
            script: "Daily".into(),
            next: Some("Hunt".into()),
        };
        manager.ask(ask, cx)
    }),
    ("clear", |cast, manager, _, cx| {
        let ask = Ask::Clear {
            tab: 1,
            revision: 0,
            account: cast.account(1, cx),
            waiting: 2,
        };
        manager.ask(ask, cx)
    }),
    ("delete", |_, manager, _, cx| {
        manager.ask_delete(SetupId::numbered(1), cx)
    }),
    ("overlap", |_, manager, _, cx| {
        let start = crate::schedules::default_start(cx);
        let trigger = crate::schedules::ScheduleTrigger::every_day(start);
        crate::schedules::save(SetupId::numbered(2), trigger, cx).unwrap();
        let id = SetupId::numbered(1);
        let setup = AccountsStore::read(cx).setup(id).unwrap();
        let overlap =
            crate::fleet::commands::schedule_overlap(id, &setup.members, trigger, cx).unwrap();
        manager.open_scope(Scope::Setup(id), cx);
        manager.edit_schedule(id, cx);
        manager.refuse_schedule(schedule::Part::Time, Says::Overlap(overlap), cx);
    }),
    ("edit-setup", |_, manager, window, cx| {
        manager.edit_setup(SetupId::numbered(1), window, cx)
    }),
    ("edit-account", |cast, manager, _, cx| {
        let account = cast.account(1, cx);
        manager.edit(Some(&account), cx)
    }),
    ("rename-account", |cast, manager, window, cx| {
        manager.open_page(cast.id(1), cx);
        manager.rename_account(window, cx)
    }),
    ("queue-refused", |cast, manager, _, cx| {
        manager.notice = Some(Notice {
            topic: Topic::Actions,
            says: Says::Refused {
                doing: "add the script to the queue on",
                accounts: vec![(cast.account(1, cx), UNAVAILABLE)],
            },
        });
    }),
];

fn shot(scene: &str, cast: Cast, act: Act) -> Vec<PathBuf> {
    let dir = crate::test_support::scratch("manager-redacted");
    let name = format!("{scene}-{}-{}", cast.room, std::process::id());
    let written = mira_ui::snapshot(&name, opening(), |window, cx| {
        cast.install(&dir, cx);
        crate::settings::set_redact(true, cx);
        cx.new(|cx| {
            let mut manager = Manager::new(cx);
            act(cast, &mut manager, window, cx);
            manager
        })
    });
    std::fs::remove_dir_all(dir).unwrap();
    written
}

#[test]
fn snapshot_redact_draws_the_same_picture_for_anyone() {
    let mut leaks = Vec::new();
    for (scene, act) in SCENES {
        let shots = shot(scene, CANARY, *act)
            .into_iter()
            .zip(shot(scene, ZEPHYR, *act));
        for ((canary, zephyr), theme) in shots.zip(["dark", "light"]) {
            if std::fs::read(&canary).unwrap() != std::fs::read(&zephyr).unwrap() {
                leaks.push(format!("{scene} in {theme}"));
            }
            std::fs::remove_file(zephyr).unwrap();
            let kept = canary.with_file_name(format!("manager-redacted-{scene}-{theme}.png"));
            std::fs::rename(canary, kept).unwrap();
        }
    }
    assert!(leaks.is_empty(), "these still show who you are: {leaks:?}");
}

fn secrets_said(cx: &mut gpui::VisualTestContext) -> Vec<&'static str> {
    cx.run_until_parked();
    let tree = accessibility_tree(cx);
    let nodes = tree["nodes"].as_object().unwrap().values();
    let text: String = nodes.map(|node| node["aria"].to_string()).collect();
    let text = text.to_lowercase();
    let mut secrets = vec!["canary", "4242"];
    secrets.retain(|secret| text.contains(secret));
    secrets
}

fn open_canary<'a>(
    dir: &Path,
    cx: &'a mut gpui::TestAppContext,
) -> (gpui::Entity<Manager>, &'a mut gpui::VisualTestContext) {
    cx.update(|cx| {
        mira_ui::init(cx);
        CANARY.install(dir, cx);
    });
    let (manager, cx) = cx.add_window_view(|_, cx| Manager::new(cx));
    cx.simulate_resize(opening());
    cx.simulate_accessibility_activation();
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&manager.read(cx).focus.clone(), cx);
    });
    (manager, cx)
}

#[gpui::test]
fn redact_hides_who_you_are_in_whatever_is_already_open(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("manager-redact-open");
    let (manager, cx) = open_canary(&dir, cx);
    for (scene, act) in SCENES {
        cx.update(|window, cx| {
            crate::settings::set_redact(false, cx);
            manager.update(cx, |manager, cx| {
                *manager = Manager::new(cx);
                act(CANARY, manager, window, cx);
                cx.notify();
            });
        });
        assert!(secrets_said(cx).contains(&"canary"), "{scene} names nobody");
        cx.update(|_, cx| crate::settings::set_redact(true, cx));
        assert_eq!(secrets_said(cx), [""; 0], "{scene} still names someone");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn menus_name_servers_and_hide_setups_while_redact_is_on(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("manager-redact-menus");
    let (manager, cx) = open_canary(&dir, cx);
    cx.update(|_, cx| crate::settings::set_redact(true, cx));
    let says = |text: &str, cx: &mut gpui::VisualTestContext| {
        assert_eq!(secrets_said(cx), [""; 0]);
        assert!(accessibility_tree(cx).to_string().contains(text), "{text}");
    };
    manager.update(cx, |manager, cx| {
        manager
            .checked
            .extend([1, 3].map(|number| CANARY.id(number)));
        cx.notify();
    });
    cx.run_until_parked();
    press("More", cx);
    keystroke("right", cx);
    says("\"label\":\"Artix\"", cx);
    keystroke("left", cx);
    keystroke("down", cx);
    keystroke("right", cx);
    says(
        "\"MenuItem\",\"on_action\":[\"Click\"],\"label\":\"Setup 2\"",
        cx,
    );
    keystroke("escape", cx);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_can_choose_its_server_while_redact_is_on(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("manager-redact-server");
    let (manager, cx) = open_canary(&dir, cx);
    cx.update(|_, cx| crate::settings::set_redact(true, cx));
    manager.update(cx, |manager, cx| manager.open_page(CANARY.id(2), cx));
    assert_eq!(secrets_said(cx), [""; 0]);
    let tree = accessibility_tree(cx).to_string();
    for server in ["Artix", "Twig"] {
        assert!(tree.contains(&format!("\"label\":\"{server}")), "{server}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_whose_name_redact_hides_says_how_to_name_it(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("manager-redact-unnamed");
    let (manager, cx) = open_canary(&dir, cx);
    let reason = |redact: bool, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| crate::settings::set_redact(redact, cx));
        manager.read_with(cx, |manager, cx| {
            manager.setup_form.as_ref().unwrap().reason(cx)
        })
    };
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.edit_setup(SetupId::numbered(1), window, cx);
            let form = manager.setup_form.as_ref().unwrap();
            set_text(&form.name, "", cx);
        });
    });
    assert_eq!(reason(false, cx), Some("Name the setup"));
    assert_eq!(reason(true, cx), Some("Turn off Redact to name the setup"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn redacted_accounts_are_found_by_the_name_shown_and_not_the_real_one(
    cx: &mut gpui::TestAppContext,
) {
    let dir = crate::test_support::scratch("manager-redact-search");
    let (manager, cx) = open_canary(&dir, cx);
    let found = |redact: bool, query: &str, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            crate::settings::set_redact(redact, cx);
            manager.update(cx, |manager, cx| manager.open_search(window, cx));
        });
        cx.run_until_parked();
        cx.simulate_input(query);
        cx.run_until_parked();
        let options = super::search::options(cx);
        manager.update(cx, |manager, cx| {
            manager.search.close();
            cx.notify();
        });
        cx.run_until_parked();
        options
    };
    assert_eq!(found(false, "canary 5", cx), ["[Canary 5]"]);
    assert_eq!(found(true, "account 5", cx), ["[Account 5]"]);
    let playing = ["[Account 1]", "Account 2", "Account 3", "Account 5"];
    for place in ["artix", "battleon"] {
        assert_eq!(found(true, place, cx), playing, "{place}");
    }
    assert_eq!(found(true, "twig", cx), ["[Account 4]", "Account 6"]);
    for secret in ["canary", "canary5", "4242"] {
        assert_eq!(found(true, secret, cx), [""; 0], "{secret}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
