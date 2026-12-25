use chrono::{DateTime, Datelike as _, NaiveTime, Utc, Weekday, WeekdaySet};
use gpui::{
    App, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Subscription,
    Task, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    Theme, Tone,
    primitives::{Alert, Button, Dialog, Field, Input, InputEvent, ToggleGroup, button::Variant},
    v_flex,
};

use super::{Manager, Topic, commands, input};
use crate::{
    accounts::{AccountsStore, setups::SetupId},
    schedules::{self, Days, NextRun, Planned, RunResult, ScheduleError, ScheduleTrigger},
    tabs::setup::{Unstarted, at_step},
    windows::clock::Hours,
};

const TIME: &str = "Enter a time like 18:30 or 6:30 PM.";
const DAYS: &str = "Choose at least one day.";
const NO_SCRIPT: &str = "Choose a script for this setup before scheduling it.";
const WEEK: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    Time,
    Days,
    Setup,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ScheduleProblem {
    Text(SharedString),
    Overlap(commands::ScheduleOverlap),
    GenericOverlap(SharedString),
}

pub(super) struct ScheduleForm {
    pub(super) open: bool,
    pub(super) setup: SetupId,
    existing: bool,
    saved_time: Option<(NaiveTime, String)>,
    pub(super) days: WeekdaySet,
    pub(super) time: Entity<Input>,
    pub(super) error: Option<(Part, ScheduleProblem)>,
    checking: Option<Task<()>>,
    _time: Subscription,
}

impl ScheduleForm {
    fn trigger(&self, cx: &App) -> Result<ScheduleTrigger, (Part, &'static str)> {
        let days = Days::of(self.days).ok_or((Part::Days, DAYS))?;
        let text = self.time.read(cx).text();
        let at = match &self.saved_time {
            Some((saved, shown)) if text == shown => *saved,
            _ => parse_time(text).ok_or((Part::Time, TIME))?,
        };
        Ok(ScheduleTrigger { at, days })
    }

    #[cfg(test)]
    pub(super) fn error_text(&self, cx: &App) -> Option<(Part, SharedString)> {
        let (part, _) = self.error.as_ref()?;
        Some((*part, self.error(*part, cx)?))
    }

    fn error(&self, part: Part, cx: &App) -> Option<SharedString> {
        self.error
            .as_ref()
            .filter(|(wrong, _)| *wrong == part)
            .map(|(_, problem)| match problem {
                ScheduleProblem::Text(message) => message.clone(),
                ScheduleProblem::Overlap(overlap) => format!(
                    "{} is also in {}, which is scheduled to start at the same time.",
                    super::super::redacted::account_name(
                        &overlap.account,
                        overlap.account_name.clone(),
                        cx,
                    ),
                    super::super::redacted::setup(overlap.setup, overlap.setup_name.clone(), cx),
                )
                .into(),
                ScheduleProblem::GenericOverlap(message) => {
                    if super::super::redacted::on(cx) {
                        "Another setup with one of these accounts is scheduled to start at the same time.".into()
                    } else {
                        message.clone()
                    }
                }
            })
    }
}

fn parse_time(text: &str) -> Option<NaiveTime> {
    let text = text.trim().to_ascii_lowercase();
    let (clock, afternoon) = match (text.strip_suffix("am"), text.strip_suffix("pm")) {
        (Some(clock), _) => (clock.trim_end(), Some(false)),
        (_, Some(clock)) => (clock.trim_end(), Some(true)),
        _ => (text.as_str(), None),
    };
    if !clock.is_ascii() {
        return None;
    }
    let (hour, minute) = match clock.split_once(':') {
        Some((hour, minute)) if hour.len() <= 2 && minute.len() == 2 => (hour, minute),
        Some(_) => return None,
        None if afternoon.is_some() && clock.len() <= 2 => (clock, "00"),
        None if matches!(clock.len(), 3 | 4) => clock.split_at(clock.len() - 2),
        None => return None,
    };
    let number = |part: &str| {
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let (hour, minute) = (number(hour)?, number(minute)?);
    let hour = match afternoon {
        None => hour,
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(afternoon) => hour % 12 + if afternoon { 12 } else { 0 },
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

fn when(at: DateTime<Utc>, now: DateTime<Utc>, hours: Hours) -> String {
    let local = schedules::local(at);
    let day = if local.year() == schedules::local(now).year() {
        local.format("%b %-d")
    } else {
        local.format("%b %-d, %Y")
    };
    format!("{day} at {}", hours.time(local.time()))
}

pub(super) fn days_text(days: WeekdaySet) -> String {
    use Weekday::{Fri, Mon, Sat, Sun, Thu, Tue, Wed};
    let list = |days: WeekdaySet| {
        let names: Vec<_> = days.iter(Mon).map(|day| day.to_string()).collect();
        names.join(", ")
    };
    let on: Vec<_> = days.iter(Mon).collect();
    match on[..] {
        [Mon] => "Mondays".into(),
        [Tue] => "Tuesdays".into(),
        [Wed] => "Wednesdays".into(),
        [Thu] => "Thursdays".into(),
        [Fri] => "Fridays".into(),
        [Sat] => "Saturdays".into(),
        [Sun] => "Sundays".into(),
        [Sat, Sun] => "Weekends".into(),
        [Mon, Tue, Wed, Thu, Fri] => "Weekdays".into(),
        [Mon, Tue, Wed, Thu, Fri, Sat, Sun] => "Daily".into(),
        [first, _, .., last] if last.days_since(first) as usize + 1 == on.len() => {
            format!("{first} to {last}")
        }
        [_, _, _, _, _, _] => format!("Daily except {}", list(WeekdaySet::ALL.difference(days))),
        _ => list(days),
    }
}

fn result_word(result: RunResult) -> &'static str {
    match result {
        RunResult::Started => "Started",
        RunResult::NoSetup => "Setup not found",
        RunResult::AccountsUnreadable => "Accounts or setups unreadable",
        RunResult::NoScript => "No script",
        RunResult::NoMembers => "No accounts",
        RunResult::DotnetUnavailable => ".NET unavailable",
        RunResult::ScriptBroken => "Script broken",
        RunResult::NeedsInputs => "Needs inputs",
        RunResult::InputsUnreadable => "Inputs unreadable",
        RunResult::Unavailable => "Unavailable",
    }
}

pub(super) type CardRow = (&'static str, String, Tone);

pub(super) fn card_rows(planned: &Planned, hours: Hours, cx: &App) -> Vec<CardRow> {
    let now = schedules::now(cx);
    let ScheduleTrigger { at, days } = planned.trigger;
    let mut rows = vec![(
        "Schedule",
        format!("{} at {}", days_text(days.set()), hours.time(at)),
        Tone::Neutral,
    )];
    if let Some(next) = planned.next {
        let (text, tone) = match next {
            NextRun::At(at) => (when(at, now, hours), Tone::Neutral),
            NextRun::Paused => ("Paused".into(), Tone::Warning),
            NextRun::Overdue => ("Overdue · After recovery".into(), Tone::Warning),
        };
        rows.push(("Next run", text, tone));
    }
    if let Some(last) = planned.last {
        let tone = match last.result {
            RunResult::Started => Tone::Neutral,
            _ => Tone::Danger,
        };
        rows.push((
            "Last run",
            format!(
                "{} · {}",
                result_word(last.result),
                when(last.at, now, hours)
            ),
            tone,
        ));
    }
    rows
}

impl Manager {
    pub(super) fn edit_schedule(&mut self, setup: SetupId, cx: &mut Context<Self>) {
        let hours = Hours::of_this_mac();
        let planned = schedules::planned(setup, cx);
        let existing = planned.is_some();
        let trigger = planned
            .map(|planned| planned.trigger)
            .unwrap_or_else(|| ScheduleTrigger::every_day(schedules::default_start(cx)));
        let text = hours.time(trigger.at);
        let saved_time = existing.then(|| (trigger.at, text.clone()));
        let example = hours.time(NaiveTime::from_hms_opt(18, 30, 0).unwrap_or_default());
        let time = input(
            text,
            |cx| Input::new("Starts at", cx).placeholder(example),
            cx,
        );
        let subscription = cx.subscribe(&time, Self::schedule_input_event);
        self.schedule = Some(ScheduleForm {
            open: true,
            setup,
            existing,
            saved_time,
            days: trigger.days.set(),
            time,
            error: None,
            checking: None,
            _time: subscription,
        });
        cx.notify();
    }

    fn schedule_input_event(
        &mut self,
        _: Entity<Input>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Submitted => self.save_schedule(cx),
            InputEvent::Changed => {
                if let Some(form) = &mut self.schedule {
                    form.saved_time = None;
                    form.checking = None;
                    if form.error.take().is_some() {
                        cx.notify();
                    }
                }
            }
        }
    }

    pub(super) fn close_schedule(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.schedule {
            form.open = false;
            form.checking = None;
            cx.notify();
        }
    }

    pub(super) fn save_schedule(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.schedule.as_ref().filter(|form| form.open) else {
            return;
        };
        let Some(setup) = AccountsStore::read(cx).setup(form.setup) else {
            return self.close_schedule(cx);
        };
        let checked = form.trigger(cx).and_then(|trigger| {
            if setup.queue.is_empty() {
                return Err((Part::Setup, NO_SCRIPT));
            }
            Ok(trigger)
        });
        let trigger = match checked {
            Ok(checked) => checked,
            Err((part, message)) => return self.refuse_schedule(part, message.into(), cx),
        };
        if let Some(overlap) = commands::schedule_overlap(setup, trigger, cx) {
            return self.refuse_schedule_with(Part::Time, ScheduleProblem::Overlap(overlap), cx);
        }
        let setup = setup.clone();
        let checking = cx.spawn(async move |this, cx| {
            let refused = match commands::check_schedule(&setup, cx).await {
                Ok(()) => None,
                Err(
                    Unstarted::ScriptBroken(message)
                    | Unstarted::InputsUnreadable(message)
                    | Unstarted::NeedsInputs(message),
                ) => Some(message),
                Err(Unstarted::DotnetUnavailable { failure, step }) => {
                    Some(at_step(step, &failure.into_message()))
                }
                Err(_) => Some(NO_SCRIPT.into()),
            };
            if let Some(message) = refused {
                let _ = this.update(cx, |this, cx| {
                    this.refuse_schedule(Part::Setup, message.into(), cx)
                });
                return;
            }
            let saved = commands::set_schedule(&setup, trigger, cx).await;
            let _ = this.update(cx, |this, cx| match saved {
                Err(error) if !error.retries() => {
                    let problem = match error {
                        ScheduleError::Overlap(message) => {
                            let overlap = AccountsStore::read(cx)
                                .setup(setup.id())
                                .and_then(|saved| commands::schedule_overlap(saved, trigger, cx));
                            match overlap {
                                Some(overlap) => (Part::Time, ScheduleProblem::Overlap(overlap)),
                                None => {
                                    (Part::Time, ScheduleProblem::GenericOverlap(message.into()))
                                }
                            }
                        }
                        other => (Part::Setup, ScheduleProblem::Text(other.to_string().into())),
                    };
                    this.refuse_schedule_with(problem.0, problem.1, cx)
                }
                saved => {
                    this.close_schedule(cx);
                    this.report_schedule_change(saved);
                }
            });
        });
        if let Some(form) = &mut self.schedule {
            form.checking = Some(checking);
        }
    }

    fn refuse_schedule(&mut self, part: Part, message: SharedString, cx: &mut Context<Self>) {
        self.refuse_schedule_with(part, ScheduleProblem::Text(message), cx);
    }

    fn refuse_schedule_with(
        &mut self,
        part: Part,
        problem: ScheduleProblem,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &mut self.schedule {
            form.checking = None;
            form.error = Some((part, problem));
            cx.notify();
        }
    }

    pub(super) fn remove_schedule(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self
            .schedule
            .as_ref()
            .filter(|form| form.open)
            .map(|form| form.setup)
        else {
            return;
        };
        self.close_schedule(cx);
        self.report_schedule_change(commands::clear_schedule(setup, cx));
    }

    pub(super) fn report_schedule_change(&mut self, result: Result<(), ScheduleError>) {
        match result {
            Err(error) if !error.retries() => {
                self.warn(Topic::Edits, format!("couldn't save the schedule: {error}"))
            }
            _ => self.settle(Topic::Edits),
        }
    }

    pub(super) fn schedule_dialog(
        &self,
        theme: &Theme,
        form: &ScheduleForm,
        hours: Hours,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let this = cx.weak_entity();
        let days = ToggleGroup::multiple(
            "schedule-days",
            "Days",
            WEEK.map(|day| day.to_string()),
            WEEK.map(|day| form.days.contains(day)),
        )
        .full_width()
        .on_toggle(move |index, on, _, cx| {
            let _ = this.update(cx, |manager, cx| {
                if let Some(form) = &mut manager.schedule {
                    if on {
                        form.days.insert(WEEK[index]);
                    } else {
                        form.days.remove(WEEK[index]);
                    }
                    form.error = None;
                    form.checking = None;
                    cx.notify();
                }
            });
        });
        let exists = form.existing;
        let description: Option<SharedString> = if cx
            .global::<crate::script_inputs::ScriptInputStore>()
            .open_error()
            .is_some()
        {
            Some("Schedules paused until saved inputs are available.".into())
        } else if !exists {
            Some(
                format!(
                    "Dailies refresh at {}",
                    hours.time(schedules::refresh_time(cx))
                )
                .into(),
            )
        } else {
            None
        };
        let error = form.error(Part::Time, cx);
        if form.open {
            form.time.update(cx, |input, cx| {
                input.set_description(error.as_ref().or(description.as_ref()).cloned(), cx);
            });
        }
        let body = v_flex()
            .gap(layout.space(4.0))
            .child(Field::new("Days", days).error(form.error(Part::Days, cx)))
            .child(
                Field::new("Starts at", div().w(px(120.0)).child(form.time.clone()))
                    .inline()
                    .when_some(description, Field::description)
                    .error(error),
            )
            .children(
                form.error(Part::Setup, cx)
                    .map(|error| Alert::new("schedule-refused", Tone::Danger, error)),
            );
        let name = AccountsStore::read(cx)
            .setup(form.setup)
            .map(|setup| super::super::redacted::setup(setup.id(), setup.name.clone(), cx))
            .unwrap_or_default();
        let close = cx.listener(|this, _: &(), _, cx| this.close_schedule(cx));
        Dialog::new("schedule-form", form.open, format!("Schedule {name}"))
            .body(body)
            .when(exists, |dialog| {
                dialog.footer_start_slot(
                    Button::new("schedule-remove", "Remove")
                        .variant(Variant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.remove_schedule(cx))),
                )
            })
            .action(
                Button::new("schedule-cancel", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.close_schedule(cx))),
            )
            .action(
                Button::new("schedule-save", "Save")
                    .variant(Variant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| this.save_schedule(cx))),
            )
            .on_close(move |window, cx| close(&(), window, cx))
    }
}
