use chrono::{DateTime, Datelike as _, NaiveDate, NaiveTime, Utc, Weekday, WeekdaySet};
use gpui::{
    App, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Subscription,
    div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    Theme, Tone, h_flex,
    primitives::{
        Button, Dialog, Field, Input, InputEvent, Numeric, Switch, ToggleGroup, button::Variant,
    },
    v_flex,
};

use super::{Manager, Topic, input};
use crate::{
    schedules::{self, Days, Plan, Planned, RunResult, Trigger},
    setups::SetupId,
};

const TIME: &str = "Enter a time as HH:MM, like 18:30.";
const DATE: &str = "Enter a date as YYYY-MM-DD, like 2026-12-24.";
const PAST: &str = "Choose a date and time in the future.";
const DAYS: &str = "Choose at least one day.";
const AFTER: &str = "Enter whole minutes from 0 to 1439.";
const GRACE: &str = "Enter whole minutes, at least 1.";
const NEW_GRACE: u32 = 60;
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
    Daily,
    Once,
    Reset,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Daily, Kind::Once, Kind::Reset];

    fn label(self) -> &'static str {
        match self {
            Kind::Daily => "Daily",
            Kind::Once => "Once",
            Kind::Reset => "After reset",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    Time,
    Date,
    Days,
    After,
    Grace,
}

pub(super) struct ScheduleForm {
    pub(super) open: bool,
    pub(super) setup: SetupId,
    pub(super) enabled: bool,
    pub(super) kind: Kind,
    pub(super) days: WeekdaySet,
    pub(super) time: Entity<Input>,
    pub(super) date: Entity<Input>,
    pub(super) after: Entity<Input>,
    pub(super) grace: Entity<Input>,
    pub(super) error: Option<(Part, SharedString)>,
    _inputs: [Subscription; 4],
}

impl ScheduleForm {
    fn plan(&self, now: DateTime<Utc>, cx: &App) -> Result<Plan, (Part, &'static str)> {
        let text = |input: &Entity<Input>| input.read(cx).text().trim().to_owned();
        let time = || {
            let text = text(&self.time);
            let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
            text.split_once(':')
                .filter(|(hour, minute)| {
                    matches!(hour.len(), 1 | 2)
                        && minute.len() == 2
                        && digits(hour)
                        && digits(minute)
                })
                .and_then(|(hour, minute)| {
                    NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0)
                })
                .ok_or((Part::Time, TIME))
        };
        let trigger = match self.kind {
            Kind::Daily => Trigger::Daily {
                at: time()?,
                days: Days::of(self.days).ok_or((Part::Days, DAYS))?,
            },
            Kind::Once => {
                let date = NaiveDate::parse_from_str(&text(&self.date), "%Y-%m-%d")
                    .map_err(|_| (Part::Date, DATE))?;
                let at = schedules::instant(date.and_time(time()?));
                if at <= now {
                    return Err((Part::Date, PAST));
                }
                Trigger::Once { at }
            }
            Kind::Reset => Trigger::Reset {
                after_minutes: text(&self.after)
                    .parse()
                    .ok()
                    .filter(|minutes| *minutes < 24 * 60)
                    .ok_or((Part::After, AFTER))?,
            },
        };
        let grace_minutes = text(&self.grace)
            .parse()
            .ok()
            .filter(|minutes| *minutes >= 1)
            .ok_or((Part::Grace, GRACE))?;
        Ok(Plan {
            enabled: self.enabled,
            trigger,
            grace_minutes,
        })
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

fn summary(plan: Plan, now: DateTime<Utc>) -> String {
    let summary = match plan.trigger {
        Trigger::Daily { at, days } => {
            let days = days.set();
            let days = if days == WeekdaySet::ALL {
                "Every day".to_owned()
            } else {
                days.iter(Weekday::Mon)
                    .map(|day| day.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!("{days} at {}", at.format("%H:%M"))
        }
        Trigger::Once { at } => when(at, now),
        Trigger::Reset { after_minutes: 0 } => "At daily reset".to_owned(),
        Trigger::Reset { after_minutes } => format!("{after_minutes} min after daily reset"),
    };
    if plan.enabled {
        summary
    } else {
        format!("{summary}, off")
    }
}

fn result_word(result: RunResult) -> &'static str {
    match result {
        RunResult::Started => "Started",
        RunResult::Missed => "Missed",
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
    let mut rows = vec![("Schedule", summary(planned.plan, now), Tone::Neutral)];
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
        let plan = schedules::planned(setup, cx).map(|planned| planned.plan);
        let (mut time, mut date, mut after) = (String::new(), String::new(), String::new());
        let mut days = WeekdaySet::ALL;
        let kind = match plan.map(|plan| plan.trigger) {
            None => Kind::Daily,
            Some(Trigger::Daily { at, days: chosen }) => {
                time = at.format("%H:%M").to_string();
                days = chosen.set();
                Kind::Daily
            }
            Some(Trigger::Once { at }) => {
                let local = schedules::local(at);
                date = local.format("%Y-%m-%d").to_string();
                time = local.format("%H:%M").to_string();
                Kind::Once
            }
            Some(Trigger::Reset { after_minutes }) => {
                after = after_minutes.to_string();
                Kind::Reset
            }
        };
        let grace = plan
            .map_or(NEW_GRACE, |plan| plan.grace_minutes)
            .to_string();
        let time = input(time, |cx| Input::new("Time", cx).placeholder("HH:MM"), cx);
        let date = input(
            date,
            |cx| Input::new("Date", cx).placeholder("YYYY-MM-DD"),
            cx,
        );
        let after = input(
            after,
            |cx| {
                Input::new("Minutes after reset", cx)
                    .numeric(Numeric {
                        min: 0,
                        max: 24 * 60 - 1,
                        step: 1,
                    })
                    .suffix("min")
            },
            cx,
        );
        let grace = input(
            grace,
            |cx| {
                Input::new("Minutes late", cx).numeric(Numeric {
                    min: 1,
                    max: 24 * 60,
                    step: 1,
                })
            },
            cx,
        );
        let inputs = [&time, &date, &after, &grace]
            .map(|input| cx.subscribe(input, Self::schedule_input_event));
        self.schedule = Some(ScheduleForm {
            open: true,
            setup,
            enabled: plan.is_none_or(|plan| plan.enabled),
            kind,
            days,
            time,
            date,
            after,
            grace,
            error: None,
            _inputs: inputs,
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
        match form.plan(schedules::now(cx), cx) {
            Ok(plan) => {
                form.open = false;
                match schedules::save(form.setup, plan, cx) {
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
        let typography = theme.typography;
        let this = cx.weak_entity();
        let change = move |edit: Box<dyn FnOnce(&mut ScheduleForm)>, cx: &mut App| {
            this.update(cx, |manager, cx| manager.change_schedule(cx, edit))
                .ok();
        };
        let on = Switch::new("schedule-on", "On", form.enabled).on_toggle({
            let change = change.clone();
            move |on, _, cx| change(Box::new(move |form| form.enabled = on), cx)
        });
        let selected = Kind::ALL
            .iter()
            .position(|kind| *kind == form.kind)
            .unwrap_or_default();
        let kind = ToggleGroup::new(
            "schedule-kind",
            "Repeat",
            Kind::ALL.map(Kind::label),
            selected,
        )
        .full_width()
        .on_select({
            let change = change.clone();
            move |index, _, cx| change(Box::new(move |form| form.kind = Kind::ALL[index]), cx)
        });
        let narrow = |input: &Entity<Input>| div().w(px(120.0)).child(input.clone());
        let fields =
            match form.kind {
                Kind::Daily => {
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
                    v_flex()
                        .gap(layout.space(4.0))
                        .child(
                            Field::new("Time", narrow(&form.time))
                                .inline()
                                .error(form.error(Part::Time)),
                        )
                        .child(Field::new("Days", days).error(form.error(Part::Days)))
                }
                Kind::Once => v_flex().child(
                    h_flex()
                        .items_start()
                        .gap(layout.space(3.0))
                        .child(div().flex_1().min_w_0().child(
                            Field::new("Date", form.date.clone()).error(form.error(Part::Date)),
                        ))
                        .child(div().flex_1().min_w_0().child(
                            Field::new("Time", form.time.clone()).error(form.error(Part::Time)),
                        )),
                ),
                Kind::Reset => {
                    let reset = schedules::reset_today(cx).map(|reset| {
                        format!(
                            "The daily reset is at {} today.",
                            schedules::local(reset).format("%H:%M")
                        )
                    });
                    v_flex().child(
                        Field::new("Minutes after reset", narrow(&form.after))
                            .inline()
                            .when_some(reset, Field::description)
                            .error(form.error(Part::After)),
                    )
                }
            };
        let grace = v_flex()
            .gap(layout.space(0.5))
            .child(
                h_flex()
                    .gap(layout.space(2.0))
                    .text_size(typography.body)
                    .line_height(typography.body_line)
                    .child("Skip if more than")
                    .child(div().w(px(64.0)).child(form.grace.clone()))
                    .child("minutes late"),
            )
            .children(form.error(Part::Grace).map(|error| {
                div()
                    .text_size(typography.secondary)
                    .line_height(typography.secondary_line)
                    .text_color(theme.destructive)
                    .child(error)
            }));
        let body = v_flex()
            .gap(layout.space(4.0))
            .child(on)
            .child(kind)
            .child(fields)
            .child(grace);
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
