use super::*;

#[test]
fn queue_selection_follows_the_entry_and_moves_to_its_neighbor_on_removal() {
    let waiting = |script: &str| QueuedJob {
        id: QueuedJobId::next(),
        script: script.into(),
        values: Some(Values::new().into()),
        state: QueueState::Waiting,
    };
    let mut queue = ["first.ts", "picked.ts", "last.ts"].map(waiting).to_vec();
    let (picked, last) = (queue[1].id, queue[2].id);
    let mut navigation = QueueNavigation::default();
    navigation.pick(Some(1), &queue);
    let selected = |navigation: &QueueNavigation, queue: &[QueuedJob]| {
        navigation.index(queue).map(|index| queue[index].id)
    };

    queue.rotate_left(1);
    assert_eq!(selected(&navigation, &queue), Some(picked));
    navigation.pick(navigation.index(&queue), &queue);
    queue.retain(|entry| entry.id != picked);
    assert_eq!(selected(&navigation, &queue), Some(last));

    let mut queue = ["a.ts", "b.ts", "c.ts", "d.ts"].map(waiting).to_vec();
    let previous: Vec<_> = queue.iter().map(|entry| entry.id).collect();
    navigation.pick(Some(1), &queue);
    queue.drain(..2);
    navigation.after_removal(&previous, 1, queue.iter().map(|row| row.id));
    assert_eq!(selected(&navigation, &queue), Some(previous[2]));
}

#[gpui::test]
fn skua_queue_rejects_defaults_and_edits_from_a_retargeted_form(cx: &mut gpui::TestAppContext) {
    let (temp, alias, _, b) = skua_alias();
    let (scripts, cx) = open_skua(&temp, &alias, cx);
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(alias.clone(), count_options(&alias));
        scripts.edit_queue(cx, |queue| {
            let id = queue.add(alias.clone(), Values::new());
            queue.set_values(id, None);
        });
        scripts.set_page(Page::Queue, cx);
    });
    cx.run_until_parked();
    tab_to(&scripts, "Use defaults", cx);
    retarget(&alias, &b);
    press(cx, "enter");
    let count = scripts.read_with(cx, |scripts, cx| {
        let queued = &scripts.queue(cx)[0];
        assert!(queued.values.is_none());
        scripts
            .inputs_form(&FormKey::Entry(queued.id))
            .unwrap()
            .read(cx)
            .text(0)
            .unwrap()
    });
    count.update(cx, |input, cx| input.set_text("23", cx));
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert!(scripts.queue(cx)[0].values.is_none())
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_unread_queue_options_keep_the_draft_until_defaults_are_accepted(
    cx: &mut gpui::TestAppContext,
) {
    let (temp, path, scripts, cx) = skua_fixture(cx, false);
    scripts.update(cx, |scripts, cx| {
        scripts.edit_queue(cx, |queue| {
            queue.add(path.clone(), Values::new());
        });
        scripts.set_page(Page::Queue, cx);
    });
    let load = |unread, cx: &mut gpui::VisualTestContext| {
        let options = if unread {
            unread_options(&path)
        } else {
            count_options(&path)
        };
        insert_options(&scripts, &path, options, cx);
    };
    let count = |cx: &mut gpui::VisualTestContext| {
        scripts.read_with(cx, |scripts, cx| {
            let key = FormKey::Entry(scripts.queue(cx)[0].id);
            scripts.inputs_form(&key).unwrap().read(cx).text(0).unwrap()
        })
    };
    load(false, cx);
    for accept in [false, true] {
        count(cx).update(cx, |input, cx| input.set_text("-", cx));
        cx.run_until_parked();
        fs::write(&path, format!("// ScriptMain( changed {accept}")).unwrap();
        scripts.update(cx, |scripts, cx| scripts.rescan(cx));
        cx.run_until_parked();
        load(true, cx);
        assert!(!enabled("Start queue", cx));
        assert!(enabled("Use defaults", cx));
        if accept {
            tab_to(&scripts, "Use defaults", cx);
            press(cx, "enter");
            assert!(enabled("Start queue", cx));
            scripts.read_with(cx, |scripts, cx| {
                assert_eq!(scripts.queue(cx)[0].values, Some(Values::new().into()))
            });
        }
        load(false, cx);
        let text = count(cx).read_with(cx, |field, _| field.text().to_owned());
        assert_eq!(text, if accept { "1" } else { "-" });
        assert_eq!(enabled("Start queue", cx), accept);
    }
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn reopening_the_queue_requires_accepting_defaults_for_an_incomplete_entry(
    cx: &mut gpui::TestAppContext,
) {
    let (temp, path, scripts, cx) = skua_fixture(cx, false);
    let saved =
        serde_json::from_value::<Values>(serde_json::json!({"Count":7,"Other":true})).unwrap();
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(path.clone(), count_options(&path));
        scripts.edit_queue(cx, |queue| {
            queue.add(path.clone(), Values::new());
            queue.add(path.clone(), saved.clone());
        });
        scripts.set_page(Page::Queue, cx);
    });
    cx.run_until_parked();
    let count = scripts.read_with(cx, |scripts, cx| {
        let key = FormKey::Entry(scripts.queue(cx)[0].id);
        scripts.inputs_form(&key).unwrap().read(cx).text(0).unwrap()
    });
    count.update(cx, |input, cx| input.set_text("", cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        scripts.update(cx, |scripts, cx| {
            assert!(scripts.queue(cx)[0].values.is_none());
            *scripts = scripts_for_client(scripts.client.clone(), &temp, window, cx);
            scripts.set_page(Page::Queue, cx);
        })
    });
    cx.run_until_parked();
    insert_options(&scripts, &path, count_options(&path), cx);
    assert!(!enabled("Start queue", cx));
    tab_to(&scripts, "Use defaults", cx);
    press(cx, "enter");
    assert!(enabled("Start queue", cx));
    scripts.read_with(cx, |scripts, cx| {
        let queue = scripts.queue(cx);
        assert_eq!(queue[0].values.as_ref().unwrap()["Count"], 1);
        assert_eq!(queue[1].values, Some(saved.into()));
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn empty_queue_values_distinguish_skua_defaults_from_scripts_with_no_inputs(
    cx: &mut gpui::TestAppContext,
) {
    let (temp, path, scripts, cx) = skua_fixture(cx, false);
    let plain = path.with_extension("ts");
    fs::write(&plain, "export default function* () {}").unwrap();
    let entries = scripts.update(cx, |scripts, cx| {
        scripts.edit_queue(cx, |queue| {
            queue.add(path, Values::new());
            queue.add(plain, Values::new());
        });
        scripts.set_page(Page::Queue, cx);
        scripts.queue(cx)
    });
    cx.run_until_parked();
    let (page, cx) = cx.add_window_view(|_, _| QueuePage {
        scripts: scripts.clone(),
        entries,
        navigation: QueueNavigation::default(),
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let shown = tree(cx).to_string();
    assert!(shown.contains("Loading inputs") && shown.contains("\"Defaults\""));
    for state in [
        QueueState::Underway(ScriptPhase::Running),
        QueueState::Ended {
            outcome: Outcome::Completed,
            took: Duration::from_secs(1),
        },
    ] {
        page.update(cx, |page, cx| {
            page.navigation.pick(Some(1), &page.entries);
            page.entries[1].state = state;
            cx.notify();
        });
        cx.run_until_parked();
        let shown = tree(cx).to_string();
        assert!(shown.contains("This script has no inputs") && !shown.contains("\"Defaults\""));
    }
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_queue_history_keeps_captured_values_after_a_declaration_changes(
    cx: &mut gpui::TestAppContext,
) {
    let (temp, path, scripts, cx) = skua_fixture(cx, false);
    let (page, cx) = cx.add_window_view(|_, _| QueuePage {
        scripts: scripts.clone(),
        entries: vec![QueuedJob {
            id: QueuedJobId::next(),
            script: path.clone(),
            values: Some(
                serde_json::from_value::<Values>(serde_json::json!({"Count":7}))
                    .unwrap()
                    .into(),
            ),
            state: QueueState::Waiting,
        }],
        navigation: QueueNavigation::default(),
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let shows_count = |cx: &mut gpui::VisualTestContext| {
        let tree = tree(cx);
        let mut labels = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .map(|node| &node["aria"]);
        assert!(!labels.clone().any(|row| row["label"] == "Items"));
        assert!(labels.any(|row| row["label"] == "Count" && row["value"] == "7"));
    };
    assert!(tree(cx).to_string().contains("Loading inputs"));
    shows_count(cx);
    scripts.update(cx, |scripts, _| {
        scripts.skua_options.insert(
            path.clone(),
            skua_field(&path, "Items", InputKind::Boolean { default: true }),
        );
    });
    for state in [
        QueueState::Underway(ScriptPhase::Running),
        QueueState::Ended {
            outcome: Outcome::Completed,
            took: Duration::from_secs(1),
        },
    ] {
        page.update(cx, |page, cx| {
            page.entries[0].state = state;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!tree(cx).to_string().contains("Loading inputs"));
        shows_count(cx);
    }
    page.update(cx, |page, cx| {
        page.entries[0].values = Some(Values::new().into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(tree(cx).to_string().contains("\"Defaults\""));
    fs::remove_dir_all(temp).unwrap();
}

const COUNT_SCRIPT: &str = r#"
export const inputs = { count: { type: "number", label: "Count", default: 1 } };
export default function* () {}
"#;

#[gpui::test]
fn queued_inputs_survive_a_tab_switch_and_navigation_ends_with_the_tab(
    cx: &mut gpui::TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("scripts/count.ts");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, COUNT_SCRIPT).unwrap();
    let (scripts, cx) = open_skua(temp.path(), &path, cx);
    let (first, second) = cx.update(|window, cx| {
        let first = scripts.read(cx).view().unwrap().entity_id();
        let second = cx.new(|cx| PlayerView::detached(window, cx));
        let client = (*scripts.read(cx).client).clone();
        client.update(cx, |client, cx| client.hold(second.clone(), window, cx));
        (first, second.entity_id())
    });
    let entries = scripts.update(cx, |scripts, cx| {
        scripts.edit_queue(cx, |queue| {
            for count in [23, 7] {
                queue.add(
                    path.clone(),
                    [("count".into(), count.into())].into_iter().collect(),
                );
            }
        });
        scripts.set_page(Page::Queue, cx);
        let entries = scripts.queue(cx);
        for entry in &entries {
            scripts.load_form(Load::Queued(entry), cx);
        }
        assert_eq!(scripts.loading.len(), 1);
        scripts
            .queue_navigation(&scripts.view().unwrap(), cx)
            .select(Some((entries[1].id, 1)));
        scripts.retarget(ToolTarget::Pinned(second), cx);
        entries
    });
    cx.run_until_parked();
    scripts.update(cx, |scripts, cx| {
        scripts.retarget(ToolTarget::Pinned(first), cx)
    });
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.queues[&first].selected, Some((entries[1].id, 1)));
        for entry in entries {
            let form = scripts
                .inputs_form(&FormKey::Entry(entry.id))
                .unwrap()
                .read(cx);
            assert_eq!(form.current_values(cx).as_ref(), entry.values.as_deref());
        }
    });

    cx.update(|window, cx| {
        use crate::tabs::registry::TabWindow as _;
        let client = (*scripts.read(cx).client).clone();
        client.update(cx, |client, cx| client.close_tab(0, window, cx));
    });
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, _| assert!(scripts.queues.is_empty()));
}

#[gpui::test]
fn a_playing_queue_waits_on_a_missing_first_row_until_it_is_fixed_or_removed(
    cx: &mut gpui::TestAppContext,
) {
    for (name, removes) in [("fixed.ts", false), ("removed.ts", true)] {
        let temp = crate::test_support::scratch("queue-inputs");
        fs::create_dir_all(temp.join("scripts")).unwrap();
        let script = temp.join("scripts").join(name);
        fs::write(&script, COUNT_SCRIPT).unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        scripts.update(cx, |scripts, cx| {
            scripts.edit_queue(cx, |queue| {
                let first = queue.add(script.clone(), Values::new());
                queue.set_values(first, None);
                queue.add(script.clone(), Values::new());
                queue.add(script, [("count".into(), 7.into())].into_iter().collect());
                queue.play();
            });
            scripts.set_page(Page::Queue, cx);
        });
        let view = scripts.read_with(cx, |scripts, _| scripts.view().unwrap());
        let revision =
            |cx: &gpui::VisualTestContext| view.read_with(cx, |view, _| view.control_revision);
        let before = revision(cx);
        cx.run_until_parked();
        let loaded = revision(cx);
        assert_eq!(loaded, before + 1, "only the default needs saving");
        let queue = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| {
                let playing = scripts.view().unwrap().read(cx).script.status().playing;
                (playing, scripts.queue(cx))
            })
        };
        let (playing, rows) = queue(cx);
        assert!(playing);
        assert_eq!(rows.len(), 3);
        assert!(rows[0].values.is_none(), "opening the editor filled it in");
        assert_eq!(rows[1].values.as_ref().unwrap()["count"], 1);
        assert_eq!(rows[2].values.as_ref().unwrap()["count"], 7);
        let shown = tree(cx).to_string();
        assert!(shown.contains("Queued inputs are missing"), "{shown}");

        tab_to(
            &scripts,
            if removes { "Remove" } else { "Use defaults" },
            cx,
        );
        press(cx, "enter");
        let (playing, rows) = queue(cx);
        assert!(playing);
        assert!(revision(cx) > loaded);
        if removes {
            assert_eq!(rows.len(), 2);
        } else {
            assert_eq!(rows[0].values.as_ref().unwrap()["count"], 1);
        }
        fs::remove_dir_all(temp).unwrap();
    }
}
