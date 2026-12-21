use super::{RemoteService, commands::Refusal};
use crate::{
    accounts::setups::SetupId,
    fleet::commands::{self, Attention, SavedSetup, SetupLaunchRequest, StartMode, Unstarted},
    tabs::setup::{DispatchOutcome, SetupCoordinator},
};
use gpui::{App, AsyncApp};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Continue,
    Fresh,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Conflicts {
    Replace,
    Skip,
}

impl From<Unstarted> for Refusal {
    fn from(unstarted: Unstarted) -> Self {
        match unstarted {
            Unstarted::Withdrawn => Refusal::Revoked,
            Unstarted::Unreadable | Unstarted::SaveScript(_) => Refusal::Unreadable,
            Unstarted::Gone => Refusal::SetupGone,
            Unstarted::NoScript => Refusal::NoScript,
            Unstarted::PlayersFailed => Refusal::PlayersFailed,
            Unstarted::DotnetUnavailable(_) => Refusal::DotnetUnavailable,
            Unstarted::ScriptBroken(_) => Refusal::Broken,
            Unstarted::Conflicts(conflicts) => Refusal::Conflicts(conflicts.names),
            Unstarted::NeedsInputs(_) => Refusal::Inputs,
            Unstarted::InputsUnreadable(_) => Refusal::InputsUnreadable,
        }
    }
}

pub(super) async fn start(
    id: SetupId,
    name: &str,
    mode: Mode,
    conflicts: Option<Conflicts>,
    cx: &mut AsyncApp,
) -> Result<(), Refusal> {
    let setup = SavedSetup::Displayed { id, name };
    let start = match mode {
        Mode::Continue => StartMode::Continue,
        Mode::Fresh => StartMode::Fresh,
    };
    let reached = commands::start_setup(
        SetupLaunchRequest {
            setup,
            start,
            conflicts: match conflicts {
                None => commands::Conflicts::Ask,
                Some(Conflicts::Replace) => commands::Conflicts::Replace,
                Some(Conflicts::Skip) => commands::Conflicts::Leave,
            },
            attention: Attention::Front,
            script: None,
        },
        |_| true,
        cx,
    )
    .await?;
    match reached.await {
        DispatchOutcome::Reached | DispatchOutcome::Withdrawn => Ok(()),
        DispatchOutcome::Unreached => Err(Refusal::Window),
    }
}

pub(super) fn revision(setup: SetupId, cx: &App) -> Option<String> {
    let version = cx
        .try_global::<SetupCoordinator>()?
        .latest_request_revision(setup)?;
    let instance = &cx.try_global::<RemoteService>()?.instance;
    Some(format!("{instance}-{version}"))
}

pub(super) fn stop(id: SetupId, name: &str, seen: &str, cx: &mut App) -> Result<(), Refusal> {
    let setup = SavedSetup::Displayed { id, name };
    let setup = setup.resolve(cx)?;
    if revision(setup.id(), cx).as_deref() != Some(seen) {
        return Err(Refusal::Stale);
    }
    commands::stop_setup(&setup.clone(), cx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts::AccountsStore, remote::commands::start_replacing};
    use serde_json::json;
    use std::path::Path;
    #[gpui::test]
    fn a_setup_whose_script_would_fail_to_start_is_refused_before_anything_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder =
            std::env::temp_dir().join(format!("mira-remote-setups-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let script = |name: &str, source: &str| {
            let path = folder.join(name);
            std::fs::write(&path, source).unwrap();
            path
        };
        let broken = script("broken.ts", "Army.\nexport default function* () {}");
        let hunt = script(
            "hunt.ts",
            r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#,
        );
        let main = json!([{ "username": "main" }]);
        std::fs::write(
            folder.join("accounts.json"),
            serde_json::to_vec(&json!({
                "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
                "setups": [
                    { "id": 1, "name": "Broken", "script": broken, "members": main },
                    { "id": 2, "name": "Hunt", "script": hunt, "members": main },
                    { "id": 3, "name": "Override", "script": hunt,
                      "members": [{ "username": "main", "assignment": { "script": broken } }] },
                    { "id": 4, "name": "Duplicate", "script": hunt,
                      "members": [{ "username": "main" }, { "username": "Main" }] },
                    { "id": 5, "name": "Custom", "script": hunt,
                      "members": [{ "username": "main", "assignment": { "script": hunt } }] },
                ],
            }))
            .unwrap(),
        )
        .unwrap();
        cx.update(|cx| {
            crate::script_inputs::init(folder.join("script-inputs.json"), cx);
            crate::remote::fake(
                &folder,
                &[("Phone", "https://phone.test", 0)],
                None,
                None,
                cx,
            );
        });
        let replace = |id, name: &str, cx: &mut gpui::TestAppContext| {
            let mut replied = cx.update(|cx| start_replacing(SetupId::numbered(id), name, cx));
            cx.run_until_parked();
            replied.try_recv().unwrap()
        };

        assert_eq!(replace(1, "Broken", cx), Err(Refusal::Broken));
        assert_eq!(replace(2, "Hunt", cx), Err(Refusal::Inputs));
        assert_eq!(replace(3, "Override", cx), Err(Refusal::Broken));
        assert_eq!(replace(5, "Custom", cx), Err(Refusal::Inputs));
        cx.update(|cx| {
            let kills = json!({ "kills": 5 }).as_object().unwrap().clone();
            crate::script_inputs::save(&hunt, kills, cx);
        });
        assert_eq!(replace(4, "Duplicate", cx), Err(Refusal::Unreadable));
        assert!(!cx.read(|cx| cx.has_global::<SetupCoordinator>()));
        assert_eq!(
            replace(2, "Hunt", cx),
            Err(Refusal::Window),
            "a ready script reaches the start, which has no game client to open"
        );
        let damaged = folder.join("damaged.json");
        std::fs::write(&damaged, "{").unwrap();
        cx.update(|cx| crate::script_inputs::init(damaged, cx));
        assert_eq!(replace(5, "Custom", cx), Err(Refusal::InputsUnreadable));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn save_setups(folder: &Path, setups: &[(Option<u64>, &str, &Path)]) {
        let setups: Vec<_> = setups
            .iter()
            .map(|(id, name, script)| {
                json!({ "id": id, "name": name, "script": script, "members": [{ "username": "main" }] })
            })
            .collect();
        std::fs::write(
            folder.join("accounts.json"),
            json!({
                "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
                "setups": setups,
            })
            .to_string(),
        )
        .unwrap();
    }

    fn edited_at_each_moment_before_a_dashboard_start(
        name: &str,
        edit: impl Fn(&Path),
        refusal: Refusal,
    ) {
        for moment in 0.. {
            let cx = gpui::TestAppContext::single();
            let folder = std::env::temp_dir().join(format!(
                "mira-remote-setups-{name}-{moment}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).unwrap();
            let hunt = folder.join("hunt.ts");
            std::fs::write(&hunt, "export default function* () {}").unwrap();
            save_setups(&folder, &[(Some(1), "Hunt", &hunt)]);
            let mut replied = cx.update(|cx| {
                crate::script_inputs::init(folder.join("script-inputs.json"), cx);
                crate::remote::fake(
                    &folder,
                    &[("Phone", "https://phone.test", 0)],
                    None,
                    None,
                    cx,
                );
                start_replacing(SetupId::numbered(1), "Hunt", cx)
            });
            for _ in 0..moment {
                assert!(cx.executor().tick());
            }
            let started = cx.read(|cx| cx.has_global::<SetupCoordinator>());
            if !started {
                edit(&folder);
                let _blocked = crate::data_file::block_replacement(folder.join("accounts.json"));
                cx.update(AccountsStore::reload);
                cx.run_until_parked();
                assert_eq!(
                    replied.try_recv().unwrap().as_ref(),
                    Err(&refusal),
                    "edited after {moment} ticks"
                );
            }
            cx.quit();
            std::fs::remove_dir_all(&folder).unwrap();
            if started {
                assert!(moment > 1);
                return;
            }
        }
    }

    #[test]
    fn a_setup_deleted_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "deleted",
            |folder| save_setups(folder, &[]),
            Refusal::SetupGone,
        );
    }

    #[test]
    fn a_setup_renamed_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "renamed",
            |folder| save_setups(folder, &[(Some(1), "Boss", &folder.join("hunt.ts"))]),
            Refusal::SetupGone,
        );
    }

    #[test]
    fn a_dashboard_start_refuses_an_id_assigned_only_in_memory() {
        edited_at_each_moment_before_a_dashboard_start(
            "unsaved",
            |folder| save_setups(folder, &[(None, "Hunt", &folder.join("hunt.ts"))]),
            Refusal::SetupGone,
        );
    }

    #[test]
    fn a_setup_given_another_script_before_its_dashboard_start_checks_the_new_one() {
        edited_at_each_moment_before_a_dashboard_start(
            "rescripted",
            |folder| {
                let legion = folder.join("legion.ts");
                std::fs::write(
                    &legion,
                    r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#,
                )
                .unwrap();
                save_setups(folder, &[(Some(1), "Hunt", &legion)]);
            },
            Refusal::Inputs,
        );
    }
}
