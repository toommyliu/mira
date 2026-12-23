use gpui::{Global, TestAppContext};
use uuid::Uuid;

use super::*;
use crate::{
    script_inputs::{Values, extract},
    tabs::{
        jobs::ScriptPhase,
        presence::{
            Login, Waits,
            fixtures::{online, queued, signing_in},
        },
    },
};

const KILLS: &str =
    r#"export const inputs = { kills: { type: "number", label: "Kills", min: 1 } };"#;

fn id(username: &str) -> AccountId {
    AccountId::of(username)
}

fn setup(members: &[&str], queue: Vec<Step>) -> Setup {
    let members = members.iter().map(|username| id(username)).collect();
    Setup::new("Daily".into(), members, queue)
}

fn kills(count: u32) -> Values {
    [("kills".to_owned(), count.into())].into_iter().collect()
}

fn read_all(
    setup: &Setup,
    source: impl Fn(&std::path::Path) -> &'static str,
) -> (Definitions, Vec<PathBuf>) {
    let mut definitions = Definitions::default();
    let read = definitions.unread(setup);
    for script in read.iter().cloned() {
        let declared = extract("script", &script, source(&script)).unwrap();
        definitions.insert(script, Ok(declared));
    }
    (definitions, read)
}

fn save_preset(script: &str, count: u32, cx: &mut App) -> Uuid {
    let script = std::path::Path::new(script);
    script_inputs::edit(script, cx, |inputs| {
        inputs.create("Short", kills(count));
    });
    script_inputs::inputs(script, cx)
        .unwrap()
        .selected_preset_id
        .unwrap()
}

fn refusal<T>(result: Result<T, Unstarted>) -> String {
    match result {
        Err(
            Unstarted::ScriptBroken(message)
            | Unstarted::NeedsInputs(message)
            | Unstarted::InputsUnreadable(message),
        ) => message,
        Err(_) => panic!("the refusal names no step"),
        Ok(_) => panic!("nothing refused the steps"),
    }
}

#[gpui::test]
fn steps_resolve_in_order_and_a_repeated_script_is_read_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        script_inputs::init(dir.path().join("inputs.json"), cx);
        let preset = save_preset("/s/hunt.ts", 300, cx);
        script_inputs::save("/s/hunt.ts".as_ref(), kills(5), cx);
        let queue = vec![
            Step::of("/s/hunt.ts"),
            Step::of("/s/boss.ts"),
            Step {
                script: "/s/hunt.ts".into(),
                preset: Some(preset),
            },
        ];
        let setup = setup(&["main"], queue.clone());
        let (definitions, read) = read_all(&setup, |script| {
            if script.ends_with("hunt.ts") {
                KILLS
            } else {
                ""
            }
        });
        assert_eq!(
            read,
            [PathBuf::from("/s/hunt.ts"), PathBuf::from("/s/boss.ts")]
        );
        let steps = definitions.resolve(&setup, Check::Start, cx).ok().unwrap();
        let resolved = |step: &Step, values: Values| ResolvedStep {
            script: step.script.clone(),
            values: values.into(),
            preset: step.preset,
        };
        assert_eq!(
            steps,
            [
                resolved(&queue[0], kills(5)),
                resolved(&queue[1], Values::new()),
                resolved(&queue[2], kills(300)),
            ]
        );
    });
}

#[gpui::test]
fn a_refused_start_names_the_step_that_failed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        script_inputs::init(dir.path().join("inputs.json"), cx);
        script_inputs::save("/s/hunt.ts".as_ref(), kills(5), cx);
        let missing = Step {
            script: "/s/boss.ts".into(),
            preset: Some(Uuid::from_u128(9)),
        };
        let resolve = |queue: Vec<Step>, cx: &App| {
            let setup = setup(&["main"], queue);
            let (definitions, _) = read_all(&setup, |_| KILLS);
            refusal(definitions.resolve(&setup, Check::Start, cx))
        };
        assert_eq!(
            resolve(vec![missing.clone()], cx),
            "boss.ts — Preset missing. Choose another preset."
        );
        assert_eq!(
            resolve(vec![Step::of("/s/hunt.ts"), missing], cx),
            "Step 2 · boss.ts — Preset missing. Choose another preset."
        );
        let unset = resolve(
            vec![
                Step::of("/s/hunt.ts"),
                Step::of("/s/hunt.ts"),
                Step::of("/s/farm.ts"),
            ],
            cx,
        );
        assert!(unset.starts_with("Step 3 · farm.ts — "), "{unset}");
        assert!(unset.contains("Kills"), "{unset}");

        let broken = setup(&["main"], vec![Step::of("/s/hunt.ts")]);
        let mut definitions = Definitions::default();
        definitions.insert(
            "/s/hunt.ts".into(),
            Err(InputError::invalid("unexpected token".into())),
        );
        assert_eq!(
            refusal(definitions.resolve(&broken, Check::Start, cx)),
            "hunt.ts — Check the script for errors in Scripts."
        );
        let empty = setup(&["main"], Vec::new());
        assert!(matches!(
            Definitions::default().resolve(&empty, Check::Start, cx),
            Err(Unstarted::NoScript)
        ));
    });
}

#[derive(Default)]
struct Sent(Vec<Dispatch>);

impl Global for Sent {}

fn send(
    presences: impl IntoIterator<Item = (&'static str, Presence)>,
    conflicts: Conflicts,
    cx: &mut App,
) -> Result<(), Unstarted> {
    let presences: HashMap<_, _> = presences
        .into_iter()
        .map(|(username, presence)| (id(username), presence))
        .collect();
    TabRegistry::supply_presences(
        move |id| presences.get(id).cloned().unwrap_or(Presence::Closed(None)),
        cx,
    );
    let steps = ["/s/daily.ts", "/s/hunt.ts"].map(|script| ResolvedStep {
        script: script.into(),
        values: Default::default(),
        preset: None,
    });
    let setup = setup(&["main", "alt1", "alt2", "removed"], Vec::new());
    let accepted = PendingRuns::edit(cx).accept();
    let attention = Attention::Background;
    dispatch(&setup, steps.into(), conflicts, attention, accepted, cx).map(drop)
}

fn install(cx: &mut App) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let accounts = ["main", "alt1", "alt2", "other"].map(|username| {
        serde_json::json!({ "name": username, "username": username, "password": "saved" })
    });
    std::fs::write(
        dir.path().join("accounts.json"),
        serde_json::json!({ "accounts": accounts }).to_string(),
    )
    .unwrap();
    crate::accounts::install_from(dir.path(), cx);
    cx.set_global(Sent::default());
    TabRegistry::bind_commands(
        |dispatch, cx| {
            cx.global_mut::<Sent>().0.push(dispatch);
            Task::ready(DispatchOutcome::Reached)
        },
        |_, _| None,
        |_, _| {},
        cx,
    );
    dir
}

fn sent(cx: &mut App) -> (BatchMode, Vec<String>) {
    let dispatch = cx.global_mut::<Sent>().0.pop().unwrap();
    assert_eq!(dispatch.steps.len(), 2);
    let targets = dispatch.targets.iter();
    let names = targets.map(|target| target.account.name.clone()).collect();
    (dispatch.mode, names)
}

fn waiting_behind_a_finished_script() -> Presence {
    let Presence::Open(mut summary) = online("/s/daily.ts", ScriptPhase::Finished) else {
        unreachable!()
    };
    Arc::make_mut(&mut summary.script).waiting = 1;
    Presence::Open(summary)
}

#[gpui::test]
fn a_member_with_any_script_running_or_waiting_is_busy(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let _dir = install(cx);
        let waiting = Presence::Waiting(Waits::ToOpen(Some(queued("/s/daily.ts"))));
        for busy in [
            online("/s/daily.ts", ScriptPhase::Running),
            online("/s/other.ts", ScriptPhase::NeedsInput),
            online("/s/daily.ts", ScriptPhase::Held),
            online("/s/daily.ts", ScriptPhase::Queued),
            waiting_behind_a_finished_script(),
            waiting,
        ] {
            let asked = send([("alt1", busy)], Conflicts::Ask, cx);
            assert!(matches!(asked, Err(Unstarted::Conflicts(busy)) if busy.names() == ["alt1"]));
        }
        assert!(cx.global::<Sent>().0.is_empty());
        let idle = [
            ("main", online("/s/daily.ts", ScriptPhase::Finished)),
            ("alt1", signing_in(Login::Online)),
        ];
        send(idle, Conflicts::Ask, cx).ok().unwrap();
        assert_eq!(
            sent(cx),
            (
                BatchMode::Enqueue,
                ["main", "alt1", "alt2"].map(String::from).to_vec()
            )
        );
    });
}

#[gpui::test]
fn each_answer_for_busy_members_sends_the_right_accounts_and_mode(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let _dir = install(cx);
        for (conflicts, mode, targets) in [
            (
                Conflicts::Replace,
                BatchMode::Replace,
                &["main", "alt1", "alt2"][..],
            ),
            (
                Conflicts::Enqueue,
                BatchMode::Enqueue,
                &["main", "alt1", "alt2"],
            ),
            (Conflicts::Skip, BatchMode::Enqueue, &["main", "alt2"]),
        ] {
            let busy = [("alt1", online("/s/other.ts", ScriptPhase::Running))];
            send(busy, conflicts, cx).ok().unwrap();
            let targets = targets.iter().map(ToString::to_string).collect();
            assert_eq!(sent(cx), (mode, targets));
        }
    });
}

#[gpui::test]
fn a_setup_whose_accounts_are_all_gone_refuses_but_skipping_every_busy_one_does_not(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let _dir = install(cx);
        let gone = setup(&["removed"], Vec::new());
        for conflicts in [Conflicts::Ask, Conflicts::Replace, Conflicts::Skip] {
            let accepted = PendingRuns::edit(cx).accept();
            let attention = Attention::Background;
            let refused = dispatch(&gone, Vec::new(), conflicts, attention, accepted, cx);
            assert!(matches!(refused, Err(Unstarted::NoMembers)));
        }
        let busy = ["main", "alt1", "alt2"]
            .map(|username| (username, online("/s/other.ts", ScriptPhase::Running)));
        send(busy, Conflicts::Skip, cx).ok().unwrap();
        assert_eq!(sent(cx), (BatchMode::Enqueue, Vec::new()));
    });
}

#[gpui::test]
fn a_dotnet_failure_names_the_step_only_when_there_are_several(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        script_inputs::init(dir.path().join("inputs.json"), cx);
        let step = |queue: Vec<Step>, cx: &App| {
            let setup = setup(&["main"], queue);
            let (mut definitions, _) = read_all(&setup, |_| "");
            let offline = scripting::RuntimeFailure::Setup("Offline".into());
            definitions.insert(
                "/Users/me/Farm.cs".into(),
                Err(InputError::DotnetUnavailable(offline)),
            );
            match definitions.resolve(&setup, Check::Start, cx) {
                Err(Unstarted::DotnetUnavailable { step, .. }) => step,
                _ => panic!("the runtime is missing"),
            }
        };
        let farm = Step::of("/Users/me/Farm.cs");
        assert_eq!(step(vec![farm.clone()], cx), None);
        let several = vec![Step::of("/s/hunt.ts"), farm];
        assert_eq!(step(several, cx).as_deref(), Some("Step 2 · Farm.cs"));
    });
}

#[gpui::test]
fn a_start_still_opening_a_members_window_keeps_that_member_busy(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let _dir = install(cx);
        let runs = |cx: &mut App| -> HashMap<_, _> {
            let targets = &cx.global::<Sent>().0.last().unwrap().targets;
            let run = |target: &Target| (target.account.id(), target.run.clone().unwrap());
            targets.iter().map(run).collect()
        };
        send([], Conflicts::Ask, cx).ok().unwrap();
        let first = runs(cx);
        let again = send([], Conflicts::Ask, cx);
        assert!(
            matches!(again, Err(Unstarted::Conflicts(busy)) if busy.names() == ["main", "alt1", "alt2"])
        );

        send([], Conflicts::Enqueue, cx).ok().unwrap();
        assert!(first[&id("main")].wanted());
        PendingRuns::edit(cx).cancel(&id("main"));
        assert!(!first[&id("main")].wanted() && first[&id("alt1")].wanted());

        send([], Conflicts::Replace, cx).ok().unwrap();
        assert!(!first[&id("alt1")].wanted());
        assert!(runs(cx).values().all(|run| run.wanted()));
    });
}

#[gpui::test]
fn a_failed_player_is_left_out_and_a_setup_with_no_other_member_refuses(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let _dir = install(cx);
        let broken = || signing_in(Login::Broken("the player stopped".into()));
        send([("main", broken())], Conflicts::Replace, cx)
            .ok()
            .unwrap();
        assert_eq!(sent(cx).1, ["alt1", "alt2"]);
        let all = ["main", "alt1", "alt2"].map(|username| (username, broken()));
        assert!(matches!(
            send(all, Conflicts::Replace, cx),
            Err(Unstarted::PlayersFailed)
        ));
    });
}

#[gpui::test]
fn account_stop_includes_any_running_or_waiting_script(cx: &mut TestAppContext) {
    let presences = [
        ("main", online("/s/daily.ts", ScriptPhase::Running)),
        (
            "alt1",
            Presence::Waiting(Waits::ToOpen(Some(queued("/s/daily.ts")))),
        ),
        ("alt2", online("/s/daily.ts", ScriptPhase::Queued)),
        ("alt3", online("/s/hunt.ts", ScriptPhase::Running)),
        ("alt4", signing_in(Login::Online)),
    ];
    let found = cx.read(|cx| {
        let members = presences.iter();
        stoppable(members.map(|(name, presence)| (id(name), presence)), cx)
    });
    assert_eq!(
        found,
        StoppableMembers {
            running: vec![id("main"), id("alt3")],
            waiting: vec![id("alt1"), id("alt2")],
        }
    );
}
