use super::*;

#[gpui::test]
fn a_tab_opens_with_every_script_asked_for_while_it_waited(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("launch-entries", cx);
    let main = account("main");
    let [hunt, farm, boss] = ["hunt.ts", "farm.ts", "boss.ts"].map(|name| folder.join(name));

    run(&client, &main, &hunt, false, cx);
    run(&client, &main, &farm, false, cx);
    run(&client, &main, &hunt, false, cx);
    run(&client, &main, &boss, true, cx);
    run(&client, &main, &boss, true, cx);
    take_turn(&client, cx);

    let scripts: Vec<_> = listed(&client, &main, cx)
        .into_iter()
        .map(|(script, _)| script)
        .collect();
    assert_eq!(scripts, [boss.clone(), boss, hunt.clone(), farm, hunt]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_script_asked_for_before_its_tab_opens_keeps_the_inputs_it_was_asked_with(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("launch-inputs", cx);
    let main = account("main");
    let hunt = folder.join("hunt.ts");

    cx.update(|_, cx| script_inputs::save(&hunt, kills(1), cx));
    run(&client, &main, &hunt, false, cx);
    cx.update(|_, cx| script_inputs::save(&hunt, kills(2), cx));
    take_turn(&client, cx);

    assert_eq!(listed(&client, &main, cx), [(hunt, Some(kills(1)))]);
    std::fs::remove_dir_all(folder).unwrap();
}

fn places(
    client: &Entity<Client>,
    account: &Account,
    script: &Path,
    cx: &mut gpui::VisualTestContext,
) -> (bool, usize) {
    client.read_with(cx, |client, cx| {
        let id = account.id();
        let carried = client
            .group
            .launches
            .queue
            .waiting_queues()
            .get(&id)
            .and_then(|queue| queue.next())
            == Some(script);
        let listed = client.session_of(&id, cx).map_or(0, |tab| {
            let entries = client.sessions[tab].view.read(cx).script.entries();
            entries.iter().filter(|e| e.script == script).count()
        });
        (carried, listed)
    })
}

fn shown_by(
    client: &Entity<Client>,
    account: &Account,
    cx: &mut gpui::VisualTestContext,
) -> [Option<String>; 3] {
    use crate::windows::account_card::{self, CardJob};

    client.read_with(cx, |client, cx| {
        let id = account.id();
        let states = Client::presences_across(&[client], [id.clone()], cx);
        let card = match account_card::card(account, &states[&id], Instant::now()).job {
            CardJob::Line(line) => Some(line.text.to_string()),
            CardJob::Loading(_) => None,
        };
        let tab = client.session_of(&id, cx);
        let tab = tab.map(|tab| client.sessions[tab].view.read(cx));
        let sidebar = tab.map(|tab| {
            let glance = tab.glance(Instant::now(), cx);
            let about = glance.about.map(|about| about.to_string());
            about.unwrap_or_else(|| format!("{} queued", glance.queued))
        });
        let dashboard = tab.and_then(|tab| {
            let name = &crate::remote::sent(tab, cx)["script"]["name"];
            name.as_str().map(str::to_owned)
        });
        [card, sidebar, dashboard]
    })
}

#[gpui::test]
fn a_tab_that_adopts_an_account_takes_the_scripts_its_launch_carries_at_once(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("adopted-entries", cx);
    let (main, alt) = (account("main"), account("alt"));
    let hunt = folder.join("hunt.ts");
    let waits = |account: &Account, cx: &mut gpui::VisualTestContext| {
        client.read_with(cx, |client, _| client.waiting(&account.id()).is_some())
    };
    let hunt_ts = || Some("hunt.ts".to_owned());

    run(&client, &main, &hunt, false, cx);
    assert_eq!(places(&client, &main, &hunt, cx), (true, 0));
    assert_eq!(shown_by(&client, &main, cx), [hunt_ts(), None, None]);
    let tab = opened_by_hand(&client, cx);
    tab.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
    assert_eq!(places(&client, &main, &hunt, cx), (false, 1));
    assert_eq!(
        shown_by(&client, &main, cx),
        [hunt_ts(), hunt_ts(), hunt_ts()]
    );
    assert!(!waits(&main, cx), "no login is left to wait for");

    run(&client, &alt, &hunt, false, cx);
    let tab = opened_by_hand(&client, cx);
    drops_while_signing_in(&tab, "alt", cx);
    let listed_once = (false, 1);
    let queued = [hunt_ts(), Some("1 queued".to_owned()), hunt_ts()];
    assert_eq!(places(&client, &alt, &hunt, cx), listed_once);
    assert_eq!(shown_by(&client, &alt, cx), queued);
    assert!(waits(&alt, cx), "the login still waits for its turn");
    take_turn(&client, cx);
    assert!(!tab.read_with(cx, |tab, _| tab.signed_out()));
    assert_eq!(places(&client, &alt, &hunt, cx), listed_once);
    assert_eq!(shown_by(&client, &alt, cx)[2], hunt_ts());
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_script_asked_for_after_a_tab_adopts_an_account_joins_the_ones_its_launch_carried(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("asked-after-adopting", cx);
    let (main, alt) = (account("main"), account("alt"));
    let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
    let scripts = |account: &Account, cx: &mut gpui::VisualTestContext| -> Vec<PathBuf> {
        let listed = listed(&client, account, cx);
        listed.into_iter().map(|(script, _)| script).collect()
    };

    run(&client, &main, &hunt, false, cx);
    let tab = opened_by_hand(&client, cx);
    tab.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
    run(&client, &main, &farm, false, cx);
    assert_eq!(scripts(&main, cx), [hunt.clone(), farm.clone()]);

    run(&client, &alt, &hunt, false, cx);
    let tab = opened_by_hand(&client, cx);
    drops_while_signing_in(&tab, "alt", cx);
    run(&client, &alt, &farm, true, cx);
    assert_eq!(scripts(&alt, cx), [farm.clone(), hunt.clone()]);
    take_turn(&client, cx);
    assert_eq!(scripts(&alt, cx), [farm, hunt]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_script_asked_for_an_account_follows_it_when_another_character_takes_its_tab(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("asked-follows-account", cx);
    let (main, alt) = (account("main"), account("alt"));
    let (hunt, own) = (folder.join("hunt.ts"), folder.join("own.ts"));
    let tab = opened_by_hand(&client, cx);
    tab.update(cx, |tab, cx| {
        tab.adopt(&main, Queue::default(), cx);
        tab.signed_in(crate::automation::sign_in::SignInStatus::Offline, cx);
        tab.edit_queue(cx, |queue| {
            queue.add(own.clone(), Values::new());
        });
    });
    cx.update(|_, cx| script_inputs::save(&hunt, kills(1), cx));
    run(&client, &main, &hunt, false, cx);
    let both = [
        (own.clone(), Some(Values::new())),
        (hunt.clone(), Some(kills(1))),
    ];
    assert_eq!(listed(&client, &main, cx), both);

    tab.update(cx, |tab, cx| tab.signed_in(online_as("alt"), cx));

    let own_paused = (vec![(own, Some(Values::new()))], false, None);
    let alts = |cx: &mut gpui::VisualTestContext| {
        let playing = tab.read_with(cx, |tab, _| {
            let status = tab.script.status();
            (status.playing, status.shown.clone())
        });
        (listed(&client, &alt, cx), playing.0, playing.1)
    };
    assert_eq!(alts(cx), own_paused);
    assert_eq!(places(&client, &main, &hunt, cx), (true, 0));

    take_turn(&client, cx);

    assert_eq!(listed(&client, &main, cx), [(hunt, Some(kills(1)))]);
    assert_eq!(alts(cx), own_paused);
    std::fs::remove_dir_all(folder).unwrap();
}
