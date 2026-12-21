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

use super::{Closing, Manager, Topic, commands, input};
use crate::{
    accounts::{
        AccountsStore,
        setups::{Setup, SetupId},
    },
    schedules::{self, Days, NextRun, Planned, RunResult, ScheduleTrigger},
    tabs::{
        inspector,
        setup::{Check, Definitions, Unstarted},
    },
    windows::clock::Hours,
};

const TIME: &str = "Enter a time like 18:30 or 6:30 PM.";
const DAYS: &str = "Choose at least one day.";
const NO_SCRIPT: &str = "Choose a script for this setup before scheduling it.";
const SCRIPT_BROKEN: &str = "This setup's script has an error, so a scheduled run couldn't start. Open it in Scripts to see it.";
const INPUTS_UNREADY: &str = "This setup's script inputs aren't ready, so a scheduled run couldn't start. Set them in Scripts first.";
const INPUTS_UNREADABLE: &str = "Saved script inputs can't be read, so a scheduled run couldn't start. Open Scripts to recover them.";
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
pub(super) enum Kind {
    Reset,
    Time,
}

impl Kind {
    const ALL: [Kind; 2] = [Kind::Reset, Kind::Time];

    fn label(self) -> &'static str {
        match self {
            Kind::Reset => "At daily reset",
            Kind::Time => "At a time",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    Time,
    Days,
    When,
    Setup,
}

pub(super) struct ScheduleForm {
    pub(super) open: bool,
    pub(super) setup: SetupId,
    pub(super) kind: Kind,
    pub(super) days: WeekdaySet,
    pub(super) time: Entity<Input>,
    pub(super) error: Option<(Part, SharedString)>,
    checking: Option<Task<()>>,
    _time: Subscription,
}

impl ScheduleForm {
    fn trigger(&self, cx: &App) -> Result<ScheduleTrigger, (Part, &'static str)> {
        let days = Days::of(self.days).ok_or((Part::Days, DAYS))?;
        Ok(match self.kind {
            Kind::Reset => ScheduleTrigger::Reset { days },
            Kind::Time => ScheduleTrigger::Daily {
                at: parse_time(self.time.read(cx).text()).ok_or((Part::Time, TIME))?,
                days,
            },
        })
    }

    pub(super) fn next_reset(&self, hours: Hours, cx: &App) -> Option<String> {
        let days = Days::of(self.days).filter(|_| self.kind == Kind::Reset)?;
        if cx
            .global::<crate::script_inputs::ScriptInputStore>()
            .open_error()
            .is_some()
        {
            return Some("Schedules paused until saved inputs are available.".into());
        }
        let next = schedules::next(ScheduleTrigger::Reset { days }, cx)?;
        Some(format!(
            "Next run {}",
            when(next, schedules::now(cx), hours)
        ))
    }

    fn error(&self, part: Part) -> Option<SharedString> {
        self.error
            .as_ref()
            .filter(|(wrong, _)| *wrong == part)
            .map(|(_, message)| message.clone())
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

fn summary(trigger: ScheduleTrigger, hours: Hours) -> String {
    let (days, when) = match trigger {
        ScheduleTrigger::Daily { at, days } => (days, format!("at {}", hours.time(at))),
        ScheduleTrigger::Reset { days } => (days, "at daily reset".to_owned()),
    };
    let days = days.set();
    let days = if days == WeekdaySet::ALL {
        "Every day".to_owned()
    } else {
        days.iter(Weekday::Mon)
            .map(|day| day.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!("{days} {when}")
}

fn result_word(result: RunResult) -> &'static str {
    match result {
        RunResult::Started => "Started",
        RunResult::NoSetup => "Setup not found",
        RunResult::AccountsUnreadable => "Accounts unreadable",
        RunResult::NoScript => "No script",
        RunResult::DotnetUnavailable => ".NET unavailable",
        RunResult::ScriptBroken => "Script broken",
        RunResult::NeedsInputs => "Needs inputs",
        RunResult::InputsUnreadable => "Inputs unreadable",
        RunResult::Unavailable => "Unavailable",
    }
}

pub(super) type CardRow = (&'static str, String, Tone);

pub(super) fn card_rows(planned: &Planned, now: DateTime<Utc>, hours: Hours) -> Vec<CardRow> {
    let mut rows = vec![("Schedule", summary(planned.trigger, hours), Tone::Neutral)];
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

pub(super) fn next_run(planned: &Planned, now: DateTime<Utc>, hours: Hours) -> Option<String> {
    match planned.next? {
        NextRun::At(at) => Some(format!("Next {}", when(at, now, hours))),
        NextRun::Paused => Some("Paused".into()),
        NextRun::Overdue => Some("Overdue".into()),
    }
}

impl Manager {
    pub(super) fn edit_schedule(&mut self, setup: SetupId, cx: &mut Context<Self>) {
        self.releases.remove(&Closing::Schedule);
        let hours = Hours::of_this_mac();
        let (kind, days, time) = match schedules::planned(setup, cx).map(|planned| planned.trigger)
        {
            None => (Kind::Reset, WeekdaySet::ALL, String::new()),
            Some(ScheduleTrigger::Reset { days }) => (Kind::Reset, days.set(), String::new()),
            Some(ScheduleTrigger::Daily { at, days }) => (Kind::Time, days.set(), hours.time(at)),
        };
        let example = hours.time(NaiveTime::from_hms_opt(18, 30, 0).unwrap_or_default());
        let time = input(time, |cx| Input::new("Time", cx).placeholder(example), cx);
        let subscription = cx.subscribe(&time, Self::schedule_input_event);
        self.schedule = Some(ScheduleForm {
            open: true,
            setup,
            kind,
            days,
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
                    form.checking = None;
                    if form.error.take().is_some() {
                        cx.notify();
                    }
                }
            }
        }
    }

    fn change_schedule(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ScheduleForm)) {
        if let Some(form) = &mut self.schedule {
            edit(form);
            form.error = None;
            form.checking = None;
            cx.notify();
        }
    }

    pub(super) fn close_schedule(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.schedule {
            form.open = false;
            form.checking = None;
            cx.notify();
            self.release_closed(Closing::Schedule, cx, |this| {
                this.schedule.take_if(|form| !form.open);
            });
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
            setup.script.as_ref().ok_or((Part::Setup, NO_SCRIPT))?;
            Ok(trigger)
        });
        let trigger = match checked {
            Ok(checked) => checked,
            Err((part, message)) => return self.refuse_schedule(part, message.into(), cx),
        };
        if let Some(shared) = self.sharing_a_start(setup, trigger, cx) {
            return self.refuse_schedule(Part::When, shared, cx);
        }
        let setup = setup.clone();
        let checking = cx.spawn(async move |this, cx| {
            let mut definitions = Definitions::default();
            while let Some(script) = definitions.next(&setup) {
                let read = cx
                    .update(|cx| inspector::read_static(script.clone(), cx))
                    .await;
                definitions.insert(script, read);
            }
            let saved = AccountsStore::ensure_setup_ids(cx).await;
            this.update(cx, |this, cx| {
                if let Err(error) = saved {
                    this.close_schedule(cx);
                    this.report_schedule_change(Err(schedules::ScheduleError::Ids(
                        error.to_string(),
                    )));
                    return;
                }
                if AccountsStore::read(cx).setup(setup.id()) != Some(&setup) {
                    return this.refuse_schedule(
                        Part::Setup,
                        "The setup changed. Save the schedule again.".into(),
                        cx,
                    );
                }
                let message = match definitions.resolve(&setup, Check::Schedule, cx) {
                    Err(Unstarted::ScriptBroken(detail)) => {
                        detail.map_or_else(|| SCRIPT_BROKEN.into(), Into::into)
                    }
                    Err(Unstarted::InputsUnreadable(detail)) => {
                        detail.map_or_else(|| INPUTS_UNREADABLE.into(), Into::into)
                    }
                    Err(Unstarted::DotnetUnavailable(error)) => error.into_message().into(),
                    Err(Unstarted::NeedsInputs(Some(message))) => message.into(),
                    Err(_) => INPUTS_UNREADY.into(),
                    Ok(_) => return this.store_schedule(trigger, cx),
                };
                this.refuse_schedule(Part::Setup, message, cx)
            })
            .ok();
        });
        if let Some(form) = &mut self.schedule {
            form.checking = Some(checking);
        }
    }

    fn sharing_a_start(
        &self,
        setup: &Setup,
        trigger: ScheduleTrigger,
        cx: &App,
    ) -> Option<SharedString> {
        let library = AccountsStore::read(cx);
        schedules::sharing_a_start(setup.id(), trigger, cx)
            .into_iter()
            .filter_map(|other| library.setup(other))
            .find_map(|other| {
                let shared = setup.members.iter().find(|member| {
                    other
                        .members
                        .iter()
                        .any(|theirs| theirs.id() == member.id())
                })?;
                let account = library.account(&shared.id())?;
                Some(
                    format!(
                        "{} is also in {}, which is scheduled to start at the same time.",
                        account.name, other.name
                    )
                    .into(),
                )
            })
    }

    fn refuse_schedule(&mut self, part: Part, message: SharedString, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.schedule {
            form.checking = None;
            form.error = Some((part, message));
            cx.notify();
        }
    }

    fn store_schedule(&mut self, trigger: ScheduleTrigger, cx: &mut Context<Self>) {
        let Some(setup) = self.schedule.as_ref().map(|form| form.setup) else {
            return;
        };
        self.close_schedule(cx);
        self.report_schedule_change(commands::set_schedule(setup, trigger, cx));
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

    pub(super) fn report_schedule_change(&mut self, result: Result<(), schedules::ScheduleError>) {
        match result {
            Err(error @ (schedules::ScheduleError::Ids(_) | schedules::ScheduleError::Unsaved)) => {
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
        let change = move |edit: Box<dyn FnOnce(&mut ScheduleForm)>, cx: &mut App| {
            this.update(cx, |manager, cx| manager.change_schedule(cx, edit))
                .ok();
        };
        let days = ToggleGroup::multiple(
            "schedule-days",
            "Days",
            WEEK.map(|day| day.to_string()),
            WEEK.map(|day| form.days.contains(day)),
        )
        .full_width()
        .on_toggle({
            let change = change.clone();
            move |index, on, _, cx| {
                let day = WEEK[index];
                change(
                    Box::new(move |form| {
                        if on {
                            form.days.insert(day);
                        } else {
                            form.days.remove(day);
                        }
                    }),
                    cx,
                )
            }
        });
        let selected = Kind::ALL
            .iter()
            .position(|kind| *kind == form.kind)
            .unwrap_or_default();
        let kind = ToggleGroup::new(
            "schedule-kind",
            "When",
            Kind::ALL.map(Kind::label),
            selected,
        )
        .full_width()
        .on_select(move |index, _, cx| {
            change(Box::new(move |form| form.kind = Kind::ALL[index]), cx)
        });
        let body = v_flex()
            .gap(layout.space(4.0))
            .child(Field::new("Days", days).error(form.error(Part::Days)))
            .child(
                Field::new("When", kind)
                    .when_some(form.next_reset(hours, cx), Field::description)
                    .error(form.error(Part::When)),
            )
            .when(form.kind == Kind::Time, |body| {
                body.child(
                    Field::new("Time", div().w(px(120.0)).child(form.time.clone()))
                        .inline()
                        .error(form.error(Part::Time)),
                )
            })
            .children(
                form.error(Part::Setup)
                    .map(|error| Alert::new("schedule-refused", Tone::Danger, error)),
            );
        let exists = schedules::planned(form.setup, cx).is_some();
        let name = AccountsStore::read(cx)
            .setup(form.setup)
            .map(|setup| setup.name.as_str())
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
