use std::{sync::Arc, time::Duration};

use serde::Deserialize;
use tokio::sync::watch;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, Event, Loader, Packets, Subscription},
    domain::{
        self,
        arguments::{Millis, Wanted},
        combat::{self, Farmed, Goal, Skill, TargetSearch},
        inventory::ItemQuery,
        profiles::{Profile, ProfileChoice, ProfileError, ProfileLibrary},
        rotation::Fighter,
        world::{Monster, MonsterQuery},
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Target,
    HasTarget,
    Attack {
        query: MonsterQuery,
    },
    UseSkill {
        skill: Skill,
        #[serde(default, deserialize_with = "present")]
        target: Option<MonsterQuery>,
        force: Option<bool>,
        wait_until_ready: Option<bool>,
    },
    CanUseSkill {
        skill: Skill,
    },
    SkillCooldown {
        skill: Skill,
    },
    CancelTarget,
    CancelAutoAttack,
    Exit,
    Kill {
        query: MonsterQuery,
        skills: Option<Vec<Skill>>,
        skill_interval_ms: Option<Millis>,
        target_priority: Option<Vec<MonsterQuery>>,
        profile: Option<ProfileChoice>,
    },
    Hunt {
        query: MonsterQuery,
        prefer_most_matches: Option<bool>,
    },
    Farm(Box<Farm>),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Farm {
    pub(crate) monster: MonsterQuery,
    pub(crate) item: ItemQuery,
    #[serde(default, deserialize_with = "present")]
    pub(crate) quantity: Option<Wanted>,
    pub(crate) stay_in_cell: Option<bool>,
    pub(crate) prefer_most_matches: Option<bool>,
    pub(crate) skills: Option<Vec<Skill>>,
    pub(crate) skill_interval_ms: Option<Millis>,
    pub(crate) target_priority: Option<Vec<MonsterQuery>>,
    pub(crate) profile: Option<ProfileChoice>,
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    guard: combat::AttackGuard<'_>,
    profiles: &watch::Receiver<Arc<ProfileLibrary>>,
    request: Request,
) -> CallResult {
    let counter_attacks = guard.counters;
    Ok(match request {
        Request::UseSkill {
            skill,
            target,
            force,
            wait_until_ready,
        } => reply!(
            bool,
            combat::use_skill(
                loader,
                Packets::subscribe(&subscribe),
                guard,
                skill,
                target.as_ref(),
                force.unwrap_or(false),
                wait_until_ready.unwrap_or(false)
            )
            .await?
        ),
        Request::Kill {
            query,
            skills,
            skill_interval_ms,
            target_priority,
            profile,
        } => reply!(
            bool,
            combat::kill(
                loader,
                &subscribe,
                counter_attacks,
                &query,
                fighter(skills, profile, profiles)?,
                skill_interval(skill_interval_ms),
                target_priority.as_deref().unwrap_or_default(),
            )
            .await?
        ),
        Request::Hunt {
            query,
            prefer_most_matches,
        } => reply!(
            Option<Monster>,
            combat::hunt(
                loader,
                &subscribe,
                &query,
                prefer_most_matches.unwrap_or(false)
            )
            .await?
        ),
        Request::Target => reply!(Option<combat::CombatTarget>, combat::target(loader)?),
        Request::HasTarget => reply!(bool, bridge::combat::has_target(loader)?),
        Request::CanUseSkill { skill } => {
            reply!(bool, bridge::combat::can_use_skill(loader, skill.index())?)
        }
        Request::SkillCooldown { skill } => reply!(
            i32,
            bridge::combat::get_skill_cooldown_remaining(loader, skill.index())?.max(0)
        ),
        Request::Farm(farm) => reply!(Farmed, {
            let Farm {
                monster,
                item,
                quantity,
                stay_in_cell,
                prefer_most_matches,
                skills,
                skill_interval_ms,
                target_priority,
                profile,
            } = *farm;
            let wanted = quantity.unwrap_or_default();
            if wanted.needed().is_some() && !domain::has_avatar(loader)? {
                Farmed::Interrupted
            } else {
                combat::farm(
                    loader,
                    &subscribe,
                    counter_attacks,
                    Goal {
                        monster: &monster,
                        item: &item,
                        wanted,
                        search: if stay_in_cell.unwrap_or(false) {
                            TargetSearch::Cell
                        } else {
                            TargetSearch::Map {
                                most_matches: prefer_most_matches.unwrap_or(false),
                            }
                        },
                    },
                    fighter(skills, profile, profiles)?,
                    skill_interval(skill_interval_ms),
                    target_priority.as_deref().unwrap_or_default(),
                )
                .await?
            }
        }),
        Request::Exit => reply!(
            bool,
            domain::has_avatar(loader)? && combat::exit(loader, &subscribe).await?
        ),
        Request::Attack { query } => reply!(
            bool,
            domain::has_avatar(loader)? && combat::attack(loader, guard, &query).await?
        ),
        Request::CancelTarget => reply!(
            (),
            if domain::has_avatar(loader)? {
                bridge::combat::cancel_target(loader)?
            }
        ),
        Request::CancelAutoAttack => reply!(
            (),
            if domain::has_avatar(loader)? {
                bridge::combat::cancel_auto_attack(loader)?
            }
        ),
    })
}

fn skill_interval(interval: Option<Millis>) -> Duration {
    interval.map_or(combat::TICK, |interval| {
        Duration::from(interval).max(combat::MIN_SKILL_INTERVAL)
    })
}

fn fighter(
    skills: Option<Vec<Skill>>,
    profile: Option<ProfileChoice>,
    profiles: &watch::Receiver<Arc<ProfileLibrary>>,
) -> Result<Fighter, ProfileError> {
    Ok(match (skills, profile) {
        (Some(_), Some(_)) => return Err(ProfileError::Conflict),
        (Some(skills), None) => Fighter::fixed(Profile::from_skills(&skills)),
        (None, None) => Fighter::fixed(Profile::generic()),
        (None, Some(ProfileChoice::Inline(profile))) => Fighter::fixed(profile),
        (None, Some(ProfileChoice::Named(name))) => {
            Fighter::named(name.clone().into(), profiles.clone())
                .ok_or_else(|| ProfileError::Unknown(name.into()))?
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::{
            counter_attack::CounterAttacks,
            testing::{FakeLoader, readiness},
        },
    };

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" => Ok(Value::Bool(false)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            "combat.getTarget" => Ok(Value::Null),
            "combat.hasTarget" | "combat.canUseSkill" => Ok(Value::Bool(false)),
            "combat.getSkillCooldownRemaining" => Ok(Value::Number(0.0)),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        let frogzard = || MonsterQuery::Name("Frogzard".into());
        let skill = || serde_json::from_value::<Skill>(json!(1)).unwrap();
        for (request, expected) in [
            (Request::Target, json!(null)),
            (Request::HasTarget, json!(false)),
            (Request::Attack { query: frogzard() }, json!(false)),
            (
                Request::UseSkill {
                    skill: skill(),
                    target: None,
                    force: None,
                    wait_until_ready: Some(true),
                },
                json!(false),
            ),
            (Request::CanUseSkill { skill: skill() }, json!(false)),
            (Request::SkillCooldown { skill: skill() }, json!(0)),
            (Request::CancelTarget, json!(null)),
            (Request::CancelAutoAttack, json!(null)),
            (Request::Exit, json!(false)),
            (
                Request::Kill {
                    query: frogzard(),
                    skills: None,
                    skill_interval_ms: None,
                    target_priority: None,
                    profile: None,
                },
                json!(false),
            ),
            (
                Request::Hunt {
                    query: frogzard(),
                    prefer_most_matches: Some(true),
                },
                json!(null),
            ),
            (
                Request::Farm(Box::new(Farm {
                    monster: frogzard(),
                    item: ItemQuery::Name("Frogzard Tooth".into()),
                    quantity: Some(2.into()),
                    stay_in_cell: None,
                    prefer_most_matches: None,
                    skills: None,
                    skill_interval_ms: None,
                    target_priority: None,
                    profile: None,
                })),
                json!("interrupted"),
            ),
        ] {
            assert_eq!(
                serve(
                    &loader,
                    |wants| events.subscribe(wants),
                    (&CounterAttacks::default()).into(),
                    &watch::channel(Arc::new(ProfileLibrary::default())).1,
                    request.clone()
                )
                .await,
                Ok(expected),
                "{request:?}"
            );
        }
    }

    #[test]
    fn inline_profiles_report_invalid_amounts() {
        for (amount, reason) in [
            (json!("33.3%"), "whole percent"),
            (json!(-1), "whole number of points"),
        ] {
            let request = json!({
                "op": "kill", "query": "*",
                "profile": {
                    "onCooldown": "skip",
                    "steps": [{ "skill": 1, "when": [{ "type": "mp", "atMost": amount }] }]
                }
            });
            let error = serde_json::from_value::<Request>(request).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[tokio::test]
    async fn kill_and_farm_validate_profiles_before_fighting() {
        let loader = FakeLoader::new(|callback, _| panic!("{callback} was called"));
        let events = Events::default();
        let kill = |skills: Option<Vec<Skill>>, profile: serde_json::Value| Request::Kill {
            query: MonsterQuery::Name("Frogzard".into()),
            skills,
            skill_interval_ms: None,
            target_priority: None,
            profile: serde_json::from_value(profile).unwrap(),
        };
        for (request, error) in [
            (
                kill(None, json!("Missing")),
                ProfileError::Unknown("Missing".into()),
            ),
            (
                serde_json::from_value(json!({
                    "op": "farm", "monster": "Frogzard", "item": "Gem",
                    "quantity": 0, "profile": "Missing"
                }))
                .unwrap(),
                ProfileError::Unknown("Missing".into()),
            ),
            (
                kill(
                    Some(Vec::new()),
                    json!({ "onCooldown": "skip", "steps": [] }),
                ),
                ProfileError::Conflict,
            ),
        ] {
            assert_eq!(
                serve(
                    &loader,
                    |wants| events.subscribe(wants),
                    (&CounterAttacks::default()).into(),
                    &watch::channel(Arc::new(ProfileLibrary::default())).1,
                    request
                )
                .await,
                Err(error.into())
            );
        }
    }
}
