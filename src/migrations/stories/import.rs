use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt as _};

use anyhow::{Context as _, ensure};
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::{data_file, script_inputs::Store};

impl Demo {
    pub(super) fn import(&mut self, scenario: Scenario, cx: &mut Context<Self>) {
        let mut fixture = self.fixture.take();
        let work = cx.background_spawn(async move {
            let mut steps = Vec::new();
            let outcome = run(
                &mut fixture,
                matches!(scenario, Scenario::Interrupted),
                &mut steps,
            );
            (fixture, steps, outcome)
        });
        self.playback = Some(cx.spawn(async move |this, cx| {
            let (fixture, steps, outcome) = work.await;
            this.update(cx, |demo, _| demo.fixture = fixture).ok();
            for step in steps {
                this.update(cx, |demo, cx| demo.state.write(cx, step)).ok();
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
            }
            this.update(cx, |demo, cx| match outcome {
                Ok(summary) => demo.finish(summary, cx),
                Err(error) => demo.state.write(
                    cx,
                    State::Failed {
                        title: "Mira couldn’t import the saved inputs".into(),
                        message: "Retry to finish importing from v0.5.5.".into(),
                        details: error.to_string().into(),
                        can_continue: false,
                    },
                ),
            })
            .ok();
        }));
    }
}

fn run(
    fixture: &mut Option<TempDir>,
    interrupt: bool,
    steps: &mut Vec<State>,
) -> anyhow::Result<String> {
    let root = match fixture {
        Some(dir) => dir,
        None => fixture.insert(tempfile::Builder::new().prefix("mira-import-").tempdir()?),
    }
    .path();
    let legacy = root.join("script-inputs.json");
    let folder = root.join("inputs");
    let hunt = root.join("hunt.ts");
    let scripts = BTreeMap::from([
        (
            root.join("farm.ts"),
            json!({"item": "Bone Dust", "quantity": 20}),
        ),
        (hunt.clone(), json!({"monster": "Frogzard", "kills": 12})),
    ]);
    if !legacy.try_exists()? {
        data_file::write_json(&legacy, &scripts)?;
    }

    let mut blocked = Ok(());
    let store = Store::open_with_progress(legacy.clone(), folder.clone(), |done, total| {
        steps.push(inputs(done, total));
        if interrupt && done == 1 {
            blocked = fs::set_permissions(&folder, fs::Permissions::from_mode(0o500));
        }
    });
    if interrupt {
        blocked?;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    }
    if let Some(error) = store.open_error() {
        anyhow::bail!("{error}");
    }
    drop(store);

    steps.push(Scenario::Verification.initial());
    let mut repeated = false;
    let reopened = Store::open_with_progress(legacy, folder, |_, _| repeated = true);
    if let Some(error) = reopened.open_error() {
        anyhow::bail!("{error}");
    }
    ensure!(!repeated, "Reopening started a second import");
    for (path, values) in &scripts {
        ensure!(
            reopened.fixture_values(path) == values.as_object(),
            "Saved inputs changed on reopen"
        );
    }
    let saved = reopened
        .fixture_values(&hunt)
        .context("Missing Hunt inputs")?;
    Ok(format!(
        "Verified on reopen · Hunt · {} × {}",
        saved["monster"].as_str().context("Missing Hunt monster")?,
        saved["kills"]
    ))
}
