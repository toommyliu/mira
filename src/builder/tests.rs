use std::{fs, path::Path};

use super::{
    compile::MARKER,
    file::{Opened, is_built, parse},
    *,
};

pub(crate) fn action(kind: Kind, values: &[(&str, &str)]) -> Step {
    Step::new(Node::Do(filled(kind, values)))
}

pub(crate) fn check(kind: CheckKind, values: &[(&str, &str)]) -> Check {
    Check {
        test: filled(kind, values),
        negated: false,
    }
}

fn filled<K: Spec>(kind: K, values: &[(&str, &str)]) -> Filled<K> {
    let mut filled = Filled::new(kind);
    for (key, value) in values {
        let index = kind
            .fields()
            .iter()
            .position(|field| field.key == *key)
            .unwrap_or_else(|| panic!("{} has no field named {key}", kind.label()));
        filled.set(index, (*value).to_owned());
    }
    filled
}

fn sample<K: Spec>(kind: K) -> Filled<K> {
    let mut filled = Filled::new(kind);
    for (index, field) in kind.fields().iter().enumerate() {
        let value = match (field.key, field.input) {
            ("packet", _) => "%xt%zm%cmd%1%tfer%hero%battleon%".to_owned(),
            ("quests", _) => "2857, 6552:45230".to_owned(),
            (_, Input::Text { .. }) => "Tainted Gem".to_owned(),
            (_, Input::Whole { min, max, .. }) => 7.clamp(min, max).to_string(),
            (_, Input::Choice(choices)) => choices.last().unwrap().value.to_owned(),
            (_, Input::Flag) => "true".to_owned(),
        };
        filled.set(index, value);
    }
    filled
}

fn program(steps: Vec<Step>) -> Program {
    Program {
        name: "Gem run".into(),
        steps,
        ..Program::default()
    }
}

fn looping(body: Vec<Step>) -> Step {
    Step::new(Node::Forever { body })
}

fn branch(when: Check, then: Vec<Step>, otherwise: Option<Vec<Step>>) -> Step {
    Step::new(Node::If {
        when,
        then,
        otherwise,
    })
}

fn offered() -> Vec<Template> {
    Group::ALL
        .into_iter()
        .flat_map(Group::sections)
        .flat_map(|section| section.adds.iter().copied())
        .collect()
}

fn every_step() -> Program {
    let leaves: Vec<Step> = offered()
        .into_iter()
        .filter_map(|template| match template {
            Template::Do(Kind::Stop) => None,
            Template::Do(kind) => Some(Step::new(Node::Do(sample(kind)))),
            _ => None,
        })
        .collect();
    let checks = CheckKind::ALL.into_iter().flat_map(|kind| {
        [false, true].map(|negated| {
            branch(
                Check {
                    test: sample(kind),
                    negated,
                },
                Vec::new(),
                None,
            )
        })
    });
    let mut steps = vec![Step::new(Node::Repeat {
        times: "2".into(),
        body: leaves,
    })];
    steps.extend(checks);
    steps.push(Step::new(Node::While {
        when: check(CheckKind::Alive, &[]),
        body: vec![action(Kind::Delay, &[])],
    }));
    steps.push(Step::new(Node::Wait {
        until: check(CheckKind::HasTarget, &[]),
        timeout: String::new(),
    }));
    steps.push(Step::new(Node::Wait {
        until: check(CheckKind::HasTarget, &[]),
        timeout: "30".into(),
    }));
    steps.push(looping(vec![action(Kind::Stop, &[("then", "logout")])]));
    Program {
        description: "Every step the builder offers.".into(),
        profile: "Farm".into(),
        ..program(steps)
    }
}

fn messages(program: &Program) -> Vec<(usize, String)> {
    let listed = rows(&program.steps);
    compile(program)
        .expect_err("the program has problems")
        .into_iter()
        .map(|problem| {
            let row = listed
                .iter()
                .find(|row| row.anchor == Anchor::head(problem.step))
                .expect("a problem names a step in the program");
            (row.number.unwrap(), problem.message)
        })
        .collect()
}

#[test]
fn a_program_compiles_to_the_script_its_steps_describe() {
    let program = Program {
        description: "Farms Tainted Gems and banks them.".into(),
        ..program(vec![
            action(Kind::AutoDrops, &[("items", "Tainted Gem, 18927")]),
            action(Kind::JoinMap, &[("map", "tercessuinotlim"), ("cell", "m2")]),
            Step::new(Node::While {
                when: Check {
                    negated: true,
                    ..check(
                        CheckKind::HasItem,
                        &[("item", "Tainted Gem"), ("quantity", "50")],
                    )
                },
                body: vec![
                    action(Kind::Kill, &[("monster", "Dark Makai")]),
                    branch(
                        check(CheckKind::Hp, &[("is", "atMost"), ("percent", "30")]),
                        vec![action(Kind::Rest, &[])],
                        Some(vec![action(Kind::Log, &[("message", "Still \"healthy\"")])]),
                    ),
                ],
            }),
            action(Kind::Deposit, &[("items", "Tainted Gem")]),
            action(Kind::Stop, &[("then", "logout")]),
        ])
    };
    assert_eq!(
        compile(&program).unwrap(),
        r#"// Made with Mira's script builder. Open it there to change the steps.
import { Bank, Combat, Drops, Inventory, Player, Script, type Meta } from "mira";

export const meta = {
  name: "Gem run",
  description: "Farms Tainted Gems and banks them.",
} satisfies Meta;

export default function* () {
  yield* Drops.register(["Tainted Gem", { itemId: 18927 }], { temporary: true });
  if (!(yield* Player.joinMap("tercessuinotlim", { cell: "m2" }))) failed(2, "Join map (Map tercessuinotlim, Cell m2)");
  while (!(yield* Inventory.contains("Tainted Gem", 50))) {
    if (!(yield* Combat.kill("Dark Makai"))) failed(4, "Kill (Monster Dark Makai)");
    if ((yield* Player.getHp()) * 100 <= 30 * (yield* Player.getMaxHp())) {
      if (!(yield* Player.rest({ untilFull: true }))) failed(6, "Rest (Until full)");
    } else {
      console.log("Still \"healthy\"");
    }
  }
  if ((yield* Bank.depositBatch(["Tainted Gem"])).includes(false)) failed(8, "Put in bank (Items Tainted Gem)");
  yield* Script.exit({ logout: true });
}

function failed(step: number, what: string) {
  console.warn(`Step ${step} failed: ${what}`);
}
"#
    );
}

#[test]
fn a_failed_step_stops_the_script_when_the_program_asks_for_it() {
    let lenient = program(vec![action(Kind::Kill, &[("monster", "Frogzard")])]);
    let strict = Program {
        stop_on_failure: true,
        ..lenient.clone()
    };
    assert!(compile(&lenient).unwrap().contains("console.warn(`Step"));
    let strict = compile(&strict).unwrap();
    assert!(
        strict.contains("throw new Error(`Step ${step} failed"),
        "{strict}"
    );
    assert!(!strict.contains("console.warn"), "{strict}");
}

#[test]
fn the_combat_profile_applies_to_every_kill() {
    let script = compile(&Program {
        profile: "Farm".into(),
        ..program(vec![
            action(Kind::Kill, &[("monster", "*")]),
            action(
                Kind::KillFor,
                &[("monster", "Frogzard"), ("item", "412"), ("where", "cell")],
            ),
        ])
    })
    .unwrap();
    assert!(
        script.contains(r#"Combat.kill("*", { profile: "Farm" })"#),
        "{script}"
    );
    assert!(
        script.contains(
            r#"Combat.farm("Frogzard", { itemId: 412, quantity: 1 }, { stayInCell: true, profile: "Farm" })"#
        ),
        "{script}"
    );
}

#[test]
fn every_step_and_condition_compiles_to_a_script_the_runtime_can_read() {
    let program = every_step();
    let script = compile(&program).unwrap();
    let declared = crate::scripting::extract("every.ts", Path::new("every.ts"), &script)
        .unwrap_or_else(|error| panic!("{}\n{script}", error.into_message()));
    assert_eq!(declared.meta.name.as_deref(), Some("Gem run"));
    assert_eq!(
        declared.meta.description.as_deref(),
        Some("Every step the builder offers.")
    );
    assert_eq!(declared.inputs, Ok(None));
}

#[test]
fn every_step_the_catalog_offers_is_on_one_section() {
    let offered = offered();
    for (index, template) in offered.iter().enumerate() {
        assert!(
            !offered[..index].contains(template),
            "{} is on two sections",
            template.label()
        );
    }
}

#[test]
fn a_section_shows_every_field_of_the_steps_it_adds() {
    for section in Group::ALL.into_iter().flat_map(Group::sections) {
        let form = section.shows.build();
        for add in section.adds {
            match (&add.fill(&form).node, &form.node) {
                (Node::Do(added), Node::Do(form)) => {
                    for (field, _) in added.values() {
                        assert!(
                            form.values().any(|(shown, _)| shown == field),
                            "{} needs {}, which {} doesn't show",
                            add.label(),
                            field.label,
                            section.shows.label()
                        );
                    }
                }
                (Node::Do(added), _) => assert_eq!(added.values().count(), 0),
                (Node::Forever { .. }, _)
                | (Node::Repeat { .. }, Node::Repeat { .. })
                | (Node::Wait { .. }, Node::Wait { .. })
                | (Node::If { .. } | Node::While { .. }, Node::If { .. } | Node::While { .. }) => {}
                _ => panic!(
                    "{} can't take its values from {}",
                    add.label(),
                    section.shows.label()
                ),
            }
        }
    }
}

#[test]
fn a_step_filled_from_another_takes_the_values_they_share() {
    let join = action(
        Kind::JoinMap,
        &[("map", "tercessuinotlim"), ("cell", "m2"), ("pad", "Left")],
    );
    assert_eq!(
        Template::Do(Kind::JumpToCell).fill(&join).call().text(),
        "Jump to cell (Cell m2, Pad Left)"
    );
    assert_eq!(
        Template::Do(Kind::SetSpawn).fill(&join).call().text(),
        "Set spawn point"
    );

    let unless = Step::new(Node::If {
        when: Check {
            test: check(CheckKind::InMap, &[("map", "battleon")]).test,
            negated: true,
        },
        then: vec![action(Kind::Rest, &[])],
        otherwise: None,
    });
    let repeat = Template::While.fill(&unless);
    assert_eq!(
        repeat.call().text(),
        "Repeat while not (In map, Map battleon)"
    );
    assert_eq!(repeat.node.list(Branch::Main), Some(&Vec::new()));

    let wait = Step::new(Node::Wait {
        until: check(CheckKind::Alive, &[]),
        timeout: "30".into(),
    });
    assert_eq!(
        Template::Wait.fill(&wait).call().text(),
        "Wait until (Is alive, Give up after 30 s)"
    );
    assert_ne!(Template::Wait.fill(&wait).id, wait.id);
}

#[test]
fn a_step_on_its_own_says_what_its_fields_still_need() {
    assert_eq!(
        missing(&Template::Do(Kind::Kill).build()).as_deref(),
        Some("Monster is empty.")
    );
    assert_eq!(missing(&action(Kind::Kill, &[("monster", "*")])), None);
    assert_eq!(
        missing(&Template::If.build()).as_deref(),
        Some("Item is empty.")
    );
    assert_eq!(
        missing(&Step::new(Node::Repeat {
            times: "0".into(),
            body: Vec::new(),
        }))
        .as_deref(),
        Some("Times needs a whole number of 1 or more.")
    );
    assert_eq!(
        missing(&Step::new(Node::Wait {
            until: check(CheckKind::Alive, &[]),
            timeout: "soon".into(),
        }))
        .as_deref(),
        Some("Give up after needs a whole number of seconds from 1 to 86400.")
    );
    for alone in [
        Template::Forever,
        Template::While,
        Template::Do(Kind::LeaveLoop),
    ] {
        let mut step = alone.build();
        if let Some(when) = step.node.check_mut() {
            *when = check(CheckKind::Alive, &[]);
        }
        assert_eq!(missing(&step), None, "{}", alone.label());
    }
}

#[test]
fn problems_name_the_step_and_what_it_needs() {
    let program = program(vec![
        action(Kind::Kill, &[]),
        looping(vec![
            action(Kind::Buy, &[("shop", "0"), ("item", "Potion")]),
            action(Kind::LeaveLoop, &[]),
        ]),
        action(Kind::LeaveLoop, &[]),
        looping(Vec::new()),
        action(Kind::Packet, &[("packet", "moveToCell")]),
        action(Kind::AutoQuests, &[("quests", "Bone Dust")]),
        Step::new(Node::Repeat {
            times: "0".into(),
            body: Vec::new(),
        }),
        Step::new(Node::Wait {
            until: check(CheckKind::InMap, &[]),
            timeout: "soon".into(),
        }),
    ]);
    assert_eq!(
        messages(&program),
        [
            (1, "Monster is empty.".to_owned()),
            (3, "Shop ID needs a whole number from 1 to 9999999.".to_owned()),
            (5, "Leave loop only works inside a repeat.".to_owned()),
            (
                6,
                "A repeat with no steps inside never lets the game run. Add a step to it."
                    .to_owned()
            ),
            (
                7,
                "Packet needs the whole client packet, from %xt%zm% to the closing %.".to_owned()
            ),
            (
                8,
                "Quests takes quest IDs such as 2857. Add a reward's item ID after a colon, such as 6552:45230."
                    .to_owned()
            ),
            (9, "Times needs a whole number of 1 or more.".to_owned()),
            (10, "Map is empty.".to_owned()),
        ]
    );
}

#[test]
fn a_skipped_step_is_left_out_and_keeps_the_numbers_after_it() {
    let mut skipped = looping(vec![action(Kind::Kill, &[])]);
    skipped.skipped = true;
    let program = program(vec![
        skipped,
        action(Kind::Kill, &[("monster", "Frogzard")]),
    ]);
    let script = compile(&program).unwrap();
    assert!(!script.contains("while (true)"), "{script}");
    assert!(
        script.contains(r#"failed(3, "Kill (Monster Frogzard)")"#),
        "{script}"
    );
    let numbers: Vec<_> = rows(&program.steps)
        .iter()
        .map(|row| (row.number, row.skipped))
        .collect();
    assert_eq!(
        numbers,
        [
            (Some(1), true),
            (Some(2), true),
            (None, true),
            (Some(3), false)
        ]
    );
}

#[test]
fn a_note_stays_on_one_line_of_the_script() {
    let script = compile(&program(vec![action(
        Kind::Note,
        &[("text", "Bank first\nyield* Script.exit();")],
    )]))
    .unwrap();
    assert!(
        script.contains("  // Bank first yield* Script.exit();\n"),
        "{script}"
    );
}

#[test]
fn a_saved_script_opens_with_the_steps_it_was_saved_with() {
    let program = every_step();
    let text = render(&program);
    assert!(text.starts_with(MARKER));
    assert_eq!(
        parse(&text),
        Ok(Opened {
            program,
            edited: false
        })
    );
}

#[test]
fn text_that_ends_a_comment_survives_in_the_saved_steps() {
    let program = program(vec![action(Kind::Log, &[("message", "done */ really")])]);
    let text = render(&program);
    assert_eq!(text.matches("*/").count(), 2, "{text}");
    assert_eq!(parse(&text).unwrap().program, program);
}

#[test]
fn a_script_changed_by_hand_opens_with_a_warning() {
    let program = program(vec![action(Kind::Kill, &[("monster", "Frogzard")])]);
    let text = render(&program).replace(r#"Combat.kill("Frogzard")"#, r#"Combat.kill("Slime")"#);
    assert_eq!(
        parse(&text),
        Ok(Opened {
            program,
            edited: true
        })
    );
}

#[test]
fn scripts_the_builder_cannot_open_say_why() {
    let saved = render(&program(vec![action(Kind::Beep, &[])]));
    let code = saved.split("\n/* mira:builder").next().unwrap();
    assert_eq!(
        parse("export default function* () {}\n"),
        Err(ReadError::NotBuilt)
    );
    assert_eq!(parse(code), Err(ReadError::Damaged));
    assert_eq!(
        parse(&saved.replace("mira:builder 1 ", "mira:builder 2 ")),
        Err(ReadError::Newer)
    );
    assert_eq!(
        parse(&saved.replace(r#""kind": "beep""#, r#""kind": "juggle""#)),
        Err(ReadError::Damaged)
    );
}

#[test]
fn an_unfinished_program_saves_as_a_script_that_says_so() {
    let program = program(vec![
        action(Kind::Kill, &[]),
        action(Kind::Equip, &[]),
        action(Kind::Beep, &[]),
    ]);
    let text = render(&program);
    assert!(
        text.contains(
            r#"throw new Error("2 steps aren't finished. Open this script in the script builder to finish it.");"#
        ),
        "{text}"
    );
    assert!(!text.contains("Script.beep"), "{text}");
    assert_eq!(
        parse(&text),
        Ok(Opened {
            program,
            edited: false
        })
    );
}

#[test]
fn the_library_lists_built_scripts_and_skips_the_rest() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    fs::create_dir_all(root.join("farms")).unwrap();
    fs::create_dir_all(root.join("node_modules/mira")).unwrap();
    let built = program(vec![action(Kind::Beep, &[])]);
    write(&root.join("farms/Gems.ts"), &built).unwrap();
    write(&root.join("alpha.ts"), &built).unwrap();
    write(&root.join("node_modules/mira/Hidden.ts"), &built).unwrap();
    fs::write(root.join("hand.ts"), "export default function* () {}\n").unwrap();
    fs::write(root.join("notes.txt"), MARKER).unwrap();
    let listed: Vec<_> = list(root)
        .into_iter()
        .map(|saved| {
            (
                saved.name,
                saved.path.strip_prefix(root).unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("alpha".to_owned(), "alpha.ts".into()),
            ("Gems".to_owned(), "farms/Gems.ts".into())
        ]
    );
    assert!(is_built(&root.join("alpha.ts")));
    assert!(!is_built(&root.join("hand.ts")));
    assert_eq!(read(&root.join("alpha.ts")).unwrap().program, built);
    assert_eq!(read(&root.join("hand.ts")), Err(ReadError::NotBuilt));
}

#[test]
fn a_name_becomes_a_file_name_the_folder_accepts() {
    assert_eq!(file_name("  Gem run "), Some("Gem run.ts".into()));
    assert_eq!(file_name("a/b:c\\d"), Some("a-b-c-d.ts".into()));
    assert_eq!(file_name(".hidden"), Some("hidden.ts".into()));
    assert_eq!(file_name(" . "), None);
    assert_eq!(file_name(""), None);
}

fn shape(steps: &[Step]) -> Vec<String> {
    rows(steps)
        .into_iter()
        .map(|row| {
            let text = match row.anchor.part {
                Part::Head => row.step.call().text(),
                Part::Otherwise => "Otherwise".into(),
                Part::End => "End".into(),
            };
            format!("{}{text}", "  ".repeat(row.depth))
        })
        .collect()
}

fn named(name: &str) -> Step {
    action(Kind::Log, &[("message", name)])
}

fn row_of(steps: &[Step], text: &str) -> usize {
    shape(steps)
        .iter()
        .position(|line| line.trim() == text)
        .unwrap_or_else(|| panic!("no row reads {text}"))
}

fn anchor_of(steps: &[Step], text: &str) -> Anchor {
    rows(steps)[row_of(steps, text)].anchor
}

fn nested() -> Vec<Step> {
    vec![
        named("a"),
        branch(
            check(CheckKind::Alive, &[]),
            vec![named("b")],
            Some(vec![named("c")]),
        ),
        named("d"),
    ]
}

#[test]
fn rows_read_like_the_lines_of_the_script() {
    assert_eq!(
        shape(&nested()),
        [
            "Log message (Message a)",
            "If (Is alive)",
            "  Log message (Message b)",
            "Otherwise",
            "  Log message (Message c)",
            "End",
            "Log message (Message d)",
        ]
    );
    let numbers: Vec<_> = rows(&nested()).iter().map(|row| row.number).collect();
    assert_eq!(
        numbers,
        [Some(1), Some(2), Some(3), None, Some(4), None, Some(5)]
    );
}

#[test]
fn a_new_step_lands_on_the_line_after_the_selected_row() {
    let placed = |after: &str| {
        let mut steps = nested();
        let place = Place::After(anchor_of(&steps, after));
        assert!(insert(&mut steps, place, named("new")));
        shape(&steps)
    };
    assert_eq!(
        placed("Log message (Message a)")[1],
        "Log message (Message new)"
    );
    assert_eq!(placed("If (Is alive)")[2], "  Log message (Message new)");
    assert_eq!(
        placed("Log message (Message b)")[3],
        "  Log message (Message new)"
    );
    assert_eq!(placed("Otherwise")[4], "  Log message (Message new)");
    assert_eq!(placed("End")[6], "Log message (Message new)");

    let mut steps = nested();
    insert(&mut steps, Place::Start, named("first"));
    assert_eq!(shape(&steps)[0], "Log message (Message first)");
}

#[test]
fn removing_a_step_selects_its_neighbor_or_the_block_around_it() {
    let next = |text: &str| {
        let mut steps = nested();
        let id = anchor_of(&steps, text).step;
        let removed = remove(&mut steps, id).unwrap();
        assert_eq!(removed.step.id, id);
        assert!(find(&steps, id).is_none());
        removed
            .next
            .map(|next| find(&steps, next).unwrap().call().text())
    };
    assert_eq!(
        next("Log message (Message a)").as_deref(),
        Some("If (Is alive)")
    );
    assert_eq!(
        next("Log message (Message d)").as_deref(),
        Some("If (Is alive)")
    );
    assert_eq!(
        next("Log message (Message b)").as_deref(),
        Some("If (Is alive)")
    );
    assert_eq!(
        next("If (Is alive)").as_deref(),
        Some("Log message (Message d)")
    );

    let mut only = vec![named("a")];
    let id = only[0].id;
    assert_eq!(remove(&mut only, id).unwrap().next, None);
}

#[test]
fn a_duplicate_follows_the_original_and_is_its_own_step() {
    let mut steps = nested();
    let original = anchor_of(&steps, "If (Is alive)").step;
    let copy = duplicate(&mut steps, original).unwrap();
    assert_ne!(copy, original);
    assert_eq!(
        shape(&steps)[6..12],
        [
            "If (Is alive)",
            "  Log message (Message b)",
            "Otherwise",
            "  Log message (Message c)",
            "End",
            "Log message (Message d)",
        ]
    );
    let ids: Vec<_> = rows(&steps)
        .iter()
        .filter(|row| row.anchor.part == Part::Head)
        .map(|row| row.anchor.step)
        .collect();
    for (index, id) in ids.iter().enumerate() {
        assert!(!ids[..index].contains(id));
    }
}

#[test]
fn moving_a_row_carries_its_step_into_and_out_of_blocks() {
    let moved = |text: &str, to: &str| {
        let mut steps = nested();
        let (from, to) = (row_of(&steps, text), row_of(&steps, to));
        let id = rows(&steps)[from].anchor.step;
        assert_eq!(move_row(&mut steps, from, to), Some(id));
        shape(&steps)
    };
    assert_eq!(
        moved("Log message (Message a)", "If (Is alive)"),
        [
            "If (Is alive)",
            "  Log message (Message a)",
            "  Log message (Message b)",
            "Otherwise",
            "  Log message (Message c)",
            "End",
            "Log message (Message d)",
        ]
    );
    assert_eq!(
        moved("Log message (Message d)", "Log message (Message c)"),
        [
            "Log message (Message a)",
            "If (Is alive)",
            "  Log message (Message b)",
            "Otherwise",
            "  Log message (Message d)",
            "  Log message (Message c)",
            "End",
        ]
    );
    assert_eq!(
        moved("Log message (Message b)", "Otherwise"),
        [
            "Log message (Message a)",
            "If (Is alive)",
            "Otherwise",
            "  Log message (Message b)",
            "  Log message (Message c)",
            "End",
            "Log message (Message d)",
        ]
    );
    assert_eq!(
        moved("Log message (Message c)", "End"),
        [
            "Log message (Message a)",
            "If (Is alive)",
            "  Log message (Message b)",
            "Otherwise",
            "End",
            "Log message (Message c)",
            "Log message (Message d)",
        ]
    );
    assert_eq!(
        moved("If (Is alive)", "Log message (Message a)"),
        [
            "If (Is alive)",
            "  Log message (Message b)",
            "Otherwise",
            "  Log message (Message c)",
            "End",
            "Log message (Message a)",
            "Log message (Message d)",
        ]
    );
}

#[test]
fn a_block_dropped_on_its_own_rows_moves_past_the_step_after_it() {
    let mut steps = nested();
    let (from, to) = (
        row_of(&steps, "If (Is alive)"),
        row_of(&steps, "Log message (Message c)"),
    );
    assert!(move_row(&mut steps, from, to).is_some());
    assert_eq!(
        shape(&steps),
        [
            "Log message (Message a)",
            "Log message (Message d)",
            "If (Is alive)",
            "  Log message (Message b)",
            "Otherwise",
            "  Log message (Message c)",
            "End",
        ]
    );
}

#[test]
fn rows_that_are_not_steps_and_moves_that_go_nowhere_change_nothing() {
    let mut steps = nested();
    let before = shape(&steps);
    let (otherwise, end, last) = (
        row_of(&steps, "Otherwise"),
        row_of(&steps, "End"),
        row_of(&steps, "Log message (Message d)"),
    );
    assert_eq!(move_row(&mut steps, otherwise, 0), None);
    assert_eq!(move_row(&mut steps, end, 0), None);
    assert_eq!(move_row(&mut steps, last, last), None);
    assert_eq!(move_row(&mut steps, 40, 0), None);
    assert_eq!(shape(&steps), before);
}

#[test]
fn opening_a_saved_program_gives_each_step_its_own_identity() {
    let text = render(&program(nested()));
    let opened = parse(&text).unwrap().program;
    let ids: Vec<_> = rows(&opened.steps)
        .iter()
        .filter(|row| row.anchor.part == Part::Head)
        .map(|row| row.anchor.step)
        .collect();
    assert_eq!(ids.len(), 5);
    for (index, id) in ids.iter().enumerate() {
        assert!(!ids[..index].contains(id));
    }
}
