use chrono::{DateTime, Datelike as _, NaiveTime, Utc, Weekday, WeekdaySet};
use gpui::{
    App, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Subscription,
    div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    Theme, Tone,
    primitives::{Button, Dialog, Field, Input, InputEvent, ToggleGroup, button::Variant},
    v_flex,
};

use super::{Manager, Topic, input};
use crate::{
    schedules::{self, Days, Planned, RunResult, Trigger},
    setups::SetupId,
};

const TIME: &str = "Enter a time as HH:MM, like 18:30.";
const DAYS: &str = "Choose at least one day.";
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
}

pub(super) struct ScheduleForm {
    pub(super) open: bool,
    pub(super) setup: SetupId,
    pub(super) kind: Kind,
    pub(super) days: WeekdaySet,
    pub(super) time: Entity<Input>,
    pub(super) error: Option<(Part, SharedString)>,
    _time: Subscription,
}

impl ScheduleForm {
    fn trigger(&self, cx: &App) -> Result<Trigger, (Part, &'static str)> {
        let days = Days::of(self.days).ok_or((Part::Days, DAYS))?;
        Ok(match self.kind {
            Kind::Reset => Trigger::Reset { days },
            Kind::Time => {
                let text = self.time.read(cx).text().trim().to_owned();
                let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
                let at = text
                    .split_once(':')
                    .filter(|(hour, minute)| {
                        matches!(hour.len(), 1 | 2)
                            && minute.len() == 2
                            && digits(hour)
                            && digits(minute)
                    })
                    .and_then(|(hour, minute)| {
                        NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0)
                    })
                    .ok_or((Part::Time, TIME))?;
                Trigger::Daily { at, days }
            }
        })
    }

    pub(super) fn next_reset(&self, cx: &App) -> Option<String> {
        let days = Days::of(self.days).filter(|_| self.kind == Kind::Reset)?;
        let next = schedules::next(Trigger::Reset { days }, cx)?;
        Some(format!("Next run {}", when(next, schedules::now(cx))))
    }

    fn error(&self, part: Part) -> Option<SharedString> {
        self.error
            .as_ref()
            .filter(|(wrong, _)| *wrong == part)
            .map(|(_, message)| message.clone())
    }
}

fn when(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local = schedules::local(at);
    if local.year() == schedules::local(now).year() {
        local.format("%b %-d at %H:%M").to_string()
    } else {
        local.format("%b %-d, %Y at %H:%M").to_string()
    }
}

fn summary(trigger: Trigger) -> String {
    let (days, when) = match trigger {
        Trigger::Daily { at, days } => (days, format!("at {}", at.format("%H:%M"))),
        Trigger::Reset { days } => (days, "at daily reset".to_owned()),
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
        RunResult::ScriptBroken => "Script broken",
        RunResult::NeedsInputs => "Needs inputs",
        RunResult::InputsUnreadable => "Inputs unreadable",
        RunResult::Unavailable => "Couldn't open",
    }
}

pub(super) type CardRow = (&'static str, String, Tone);

pub(super) fn card_rows(planned: &Planned, now: DateTime<Utc>) -> Vec<CardRow> {
    let mut rows = vec![("Schedule", summary(planned.trigger), Tone::Neutral)];
    if let Some(next) = planned.next {
        rows.push(("Next run", when(next, now), Tone::Neutral));
    }
    if let Some(last) = planned.last {
        let tone = match last.result {
            RunResult::Started => Tone::Neutral,
            _ => Tone::Danger,
        };
        rows.push((
            "Last run",
            format!("{} · {}", result_word(last.result), when(last.at, now)),
            tone,
        ));
    }
    rows
}

impl Manager {
    pub(super) fn edit_schedule(&mut self, setup: SetupId, cx: &mut Context<Self>) {
        let (kind, days, time) = match schedules::planned(setup, cx).map(|planned| planned.trigger)
        {
            None => (Kind::Reset, WeekdaySet::ALL, String::new()),
            Some(Trigger::Reset { days }) => (Kind::Reset, days.set(), String::new()),
            Some(Trigger::Daily { at, days }) => {
                (Kind::Time, days.set(), at.format("%H:%M").to_string())
            }
        };
        let time = input(time, |cx| Input::new("Time", cx).placeholder("HH:MM"), cx);
        let subscription = cx.subscribe(&time, Self::schedule_input_event);
        self.schedule = Some(ScheduleForm {
            open: true,
            setup,
            kind,
            days,
            time,
            error: None,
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
                if let Some(form) = &mut self.schedule
                    && form.error.take().is_some()
                {
                    cx.notify();
                }
            }
        }
    }

    fn change_schedule(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ScheduleForm)) {
        if let Some(form) = &mut self.schedule {
            edit(form);
            form.error = None;
            cx.notify();
        }
    }

    pub(super) fn close_schedule(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.schedule {
            form.open = false;
            cx.notify();
        }
    }

    pub(super) fn save_schedule(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.schedule.as_mut().filter(|form| form.open) else {
            return;
        };
        match form.trigger(cx) {
            Ok(trigger) => {
                form.open = false;
                match schedules::save(form.setup, trigger, cx) {
                    Ok(()) => self.settle(Topic::Edits),
                    Err(error) => {
                        self.warn(Topic::Edits, format!("couldn't save the schedule: {error}"));
                    }
                }
            }
            Err((part, message)) => form.error = Some((part, message.into())),
        }
        cx.notify();
    }

    pub(super) fn remove_schedule(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.schedule.as_mut().filter(|form| form.open) else {
            return;
        };
        form.open = false;
        schedules::forget(form.setup, cx);
        cx.notify();
    }

    pub(super) fn schedule_dialog(
        &self,
        theme: &Theme,
        form: &ScheduleForm,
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
            .child(Field::new("When", kind).when_some(form.next_reset(cx), Field::description))
            .when(form.kind == Kind::Time, |body| {
                body.child(
                    Field::new("Time", div().w(px(120.0)).child(form.time.clone()))
                        .inline()
                        .error(form.error(Part::Time)),
                )
            });
        let exists = schedules::planned(form.setup, cx).is_some();
        let name = self
            .setup_by(form.setup)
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
