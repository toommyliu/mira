use chrono::{DateTime, NaiveTime, Utc, Weekday, WeekdaySet};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px, relative,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, h_flex,
    primitives::{
        Align, Button, Checkbox, CheckedState, Icon, Input, InputEvent, Placement, Popover, Side,
        Spinner, ToggleGroup, ToggleItem,
        button::{Size, Variant},
        icon,
    },
    v_flex,
};

use super::{Manager, NO_SCRIPT, Topic, commands, input, overview::small, with};
use crate::{
    accounts::{
        AccountsStore,
        setups::{Setup, SetupId},
    },
    fleet::{commands::ScheduleOverlap, view::SetupView},
    schedules::{
        self, Days, NextRun, Planned, RunResult, ScheduleError, ScheduleOutcome, ScheduleTrigger,
    },
    tabs::setup::{Unstarted, at_step},
    windows::{clock::Hours, redacted},
};

const NO_TIME: &str = "Enter a start time";
const TIME: &str = "Enter a time like 18:30 or 6:30 PM";
const SAME_START: &str =
    "Another setup with one of these accounts is scheduled to start at the same time.";
const DAYS: &str = "Choose at least one day";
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
    Setup,
}

#[derive(Clone, Debug)]
pub(super) enum Refusal {
    Says(SharedString),
    Overlap(ScheduleOverlap),
}

impl Refusal {
    fn text(&self, cx: &App) -> SharedString {
        match self {
            Self::Says(text) => text.clone(),
            Self::Overlap(overlap) => {
                let account = overlap.account_name.clone();
                let setup = overlap.setup_name.clone();
                ScheduleOverlap {
                    account_name: redacted::account_name(&overlap.account, account, cx).into(),
                    setup_name: redacted::setup(overlap.setup, setup, cx).into(),
                    ..overlap.clone()
                }
                .message()
                .into()
            }
        }
    }
}

pub(super) struct ScheduleForm {
    setup: Setup,
    existing: bool,
    saved_time: Option<(NaiveTime, String)>,
    pub(super) days: WeekdaySet,
    pub(super) restart_interrupted: bool,
    pub(super) time: Entity<Input>,
    error: Option<(Part, Refusal)>,
    checking: Option<Task<()>>,
    _time: Subscription,
}

impl ScheduleForm {
    fn starts_at(&self, cx: &App) -> Option<NaiveTime> {
        let text = self.time.read(cx).text();
        match &self.saved_time {
            Some((saved, shown)) if text == shown => Some(*saved),
            _ => parse_time(text),
        }
    }

    fn timeless(&self, cx: &App) -> bool {
        self.time.read(cx).text().trim().is_empty()
    }

    pub(super) fn error(&self, cx: &App) -> Option<(Part, SharedString)> {
        let (part, refusal) = self.error.as_ref()?;
        Some((*part, refusal.text(cx)))
    }

    pub(super) fn describe(&self, cx: &mut App) {
        let error = self.error(cx);
        self.time.update(cx, |time, cx| {
            time.set_invalid(matches!(error, Some((Part::Time, _))), cx);
            time.set_description(error.map(|(_, message)| message), cx);
        });
    }

    fn set_error(&mut self, error: Option<(Part, Refusal)>, cx: &mut App) {
        self.error = error;
        self.checking = None;
        self.describe(cx);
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

fn days_text(days: WeekdaySet) -> String {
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

pub(super) fn schedule_text(trigger: ScheduleTrigger, hours: Hours) -> String {
    format!(
        "{} at {}",
        days_text(trigger.days.set()),
        hours.time(trigger.at)
    )
}

pub(super) fn next_text(next: NextRun, now: DateTime<Utc>) -> String {
    let at = match next {
        NextRun::At(at) => schedules::local(at).date(),
        NextRun::Paused => return "Paused".to_owned(),
        NextRun::Overdue => return "Overdue".to_owned(),
    };
    let day = match (at - schedules::local(now).date()).num_days() {
        0 => "today".to_owned(),
        1 => "tomorrow".to_owned(),
        2..7 => at.format("%A").to_string(),
        _ => at.format("%b %-d").to_string(),
    };
    format!("Next run {day}")
}

pub(super) fn last_text(last: ScheduleOutcome, now: DateTime<Utc>, hours: Hours) -> String {
    let result = last.result.label();
    let at = schedules::local(last.at);
    let day = if at.date() == schedules::local(now).date() {
        "today".to_owned()
    } else {
        at.format("%a, %b %-d").to_string()
    };
    format!("Last run: {result} {day} at {}", hours.time(at.time()))
}

pub(super) fn field_label(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_caption(theme.typography)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .child(text.into())
}

impl Manager {
    pub(super) fn edit_schedule(&mut self, id: SetupId, cx: &mut Context<Self>) {
        let Some(setup) = AccountsStore::read(cx).setup(id).cloned() else {
            return;
        };
        let hours = Hours::of_this_mac();
        let planned = schedules::planned(id, cx);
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
            setup,
            existing,
            saved_time,
            days: trigger.days.set(),
            restart_interrupted: trigger.restart_interrupted,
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
                    form.set_error(None, cx);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn set_schedule_days(&mut self, days: WeekdaySet, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.schedule {
            form.days = days;
            form.set_error(None, cx);
            cx.notify();
        }
    }

    pub(super) fn close_schedule(&mut self, cx: &mut Context<Self>) {
        if self.schedule.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn save_schedule(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self
            .schedule
            .as_ref()
            .filter(|form| form.checking.is_none())
        else {
            return;
        };
        let Some(setup) = AccountsStore::read(cx).setup(form.setup.id()) else {
            return self.close_schedule(cx);
        };
        let Some(days) = Days::of(form.days) else {
            return;
        };
        if *setup != form.setup {
            return self.finish_schedule(Err(ScheduleError::SetupChanged), cx);
        }
        let Some(at) = form.starts_at(cx) else {
            return self.refuse_schedule(Part::Time, Refusal::Says(TIME.into()), cx);
        };
        if setup.queue.is_empty() {
            return self.refuse_schedule(Part::Setup, Refusal::Says(NO_SCRIPT.into()), cx);
        }
        let trigger = ScheduleTrigger {
            at,
            days,
            restart_interrupted: form.restart_interrupted,
        };
        if let Some(overlap) = commands::schedule_overlap(setup, trigger, cx) {
            return self.refuse_schedule(Part::Time, Refusal::Overlap(overlap), cx);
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
                    this.refuse_schedule(Part::Setup, Refusal::Says(message.into()), cx)
                });
                return;
            }
            let saved = commands::set_schedule(&setup, trigger, cx).await;
            let _ = this.update(cx, |this, cx| this.finish_schedule(saved, cx));
        });
        if let Some(form) = &mut self.schedule {
            form.checking = Some(checking);
            cx.notify();
        }
    }

    pub(super) fn refuse_schedule(&mut self, part: Part, refusal: Refusal, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.schedule {
            form.set_error(Some((part, refusal)), cx);
            cx.notify();
        }
    }

    pub(super) fn remove_schedule(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = self.schedule.as_ref().map(|form| form.setup.id()) {
            let removed = commands::clear_schedule(setup, cx);
            self.finish_schedule(removed, cx);
        }
    }

    fn finish_schedule(&mut self, result: Result<(), ScheduleError>, cx: &mut Context<Self>) {
        match result {
            Err(error) if !error.retries() => {
                let (part, refusal) = match error {
                    ScheduleError::Overlap(_) => (Part::Time, self.overlap(cx)),
                    _ => (Part::Setup, Refusal::Says(error.to_string().into())),
                };
                if let Some(form) = &mut self.schedule
                    && let Some(setup) = AccountsStore::read(cx).setup(form.setup.id())
                {
                    form.setup = setup.clone();
                }
                self.refuse_schedule(part, refusal, cx)
            }
            _ => {
                self.close_schedule(cx);
                self.settle(Topic::Edits);
            }
        }
    }

    fn overlap(&self, cx: &App) -> Refusal {
        let found = self.schedule.as_ref().and_then(|form| {
            let days = Days::of(form.days)?;
            let at = form.starts_at(cx)?;
            let setup = AccountsStore::read(cx).setup(form.setup.id())?;
            commands::schedule_overlap(
                setup,
                ScheduleTrigger {
                    at,
                    days,
                    restart_interrupted: form.restart_interrupted,
                },
                cx,
            )
        });
        found.map_or_else(|| Refusal::Says(SAME_START.into()), Refusal::Overlap)
    }

    pub(super) fn report_schedule_change(&mut self, result: Result<(), ScheduleError>) {
        match result {
            Err(error) if !error.retries() => self.warn(Topic::Edits, error.to_string()),
            _ => self.settle(Topic::Edits),
        }
    }

    pub(super) fn schedule_control(
        &self,
        theme: &Theme,
        view: &SetupView,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = view.setup.id();
        let changed = with(cx, move |this, open, cx| {
            if open {
                this.edit_schedule(id, cx);
            } else {
                this.close_schedule(cx);
            }
        });
        let this = cx.weak_entity();
        let popover = Popover::new(SharedString::from(format!("schedule-{id:?}")))
            .trigger(schedule_trigger(theme, view.planned, schedules::now(cx)))
            .content(move |_, _, cx| {
                this.update(cx, |this, cx| this.schedule_panel(cx))
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| div().into_any_element())
            })
            .placement(Placement::new(Side::Bottom, Align::Start))
            .width(px(300.0))
            .inset(px(0.0))
            .open(
                self.schedule
                    .as_ref()
                    .is_some_and(|form| form.setup.id() == id),
            )
            .stays_open_in_background()
            .on_open_change(changed);
        div()
            .debug_selector(|| "schedule-control".into())
            .child(popover)
    }

    fn schedule_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.schedule.as_ref()?;
        let theme = &cx.theme().clone();
        let planned = schedules::planned(form.setup.id(), cx);
        let hours = Hours::of_this_mac();
        let last = planned.and_then(|planned| planned.last).map(|last| {
            let failed = last.result != RunResult::Started;
            let text = last_text(last, schedules::now(cx), hours);
            note(theme, "last-run", text).when(failed, |note| note.text_color(theme.destructive))
        });
        let restart = Checkbox::new(
            "schedule-restart",
            "Restart interrupted scripts afterward",
            if form.restart_interrupted {
                CheckedState::Checked
            } else {
                CheckedState::Unchecked
            },
        )
        .on_toggle(with(cx, |this, on, cx| {
            if let Some(form) = &mut this.schedule {
                form.restart_interrupted = on;
                form.set_error(None, cx);
                cx.notify();
            }
        }));
        let wrong = match form.error(cx) {
            Some((_, message)) => Some(message),
            None if form.days.is_empty() && !form.existing => Some(DAYS.into()),
            None if form.timeless(cx) => Some(NO_TIME.into()),
            None => None,
        };
        Some(
            v_flex()
                .child(
                    v_flex()
                        .p(theme.space(3.0))
                        .gap(theme.space(2.5))
                        .child(self.schedule_days(theme, form.days, cx))
                        .child(starts_at(theme, form, hours, cx))
                        .child(restart)
                        .children(last)
                        .children(wrong.map(|wrong| problem(theme, "schedule-problem", wrong))),
                )
                .child(self.schedule_actions(theme, form, cx))
                .into_any_element(),
        )
    }

    fn schedule_days(&self, theme: &Theme, on: WeekdaySet, cx: &mut Context<Self>) -> Div {
        let toggled = with(cx, move |this, (day, on_now): (Weekday, bool), cx| {
            let mut days = on;
            if on_now {
                days.insert(day);
            } else {
                days.remove(day);
            }
            this.set_schedule_days(days, cx);
        });
        let days = ToggleGroup::multiple(
            "schedule-days",
            "Days",
            WEEK.map(|day| {
                let item = ToggleItem::new(day.to_string());
                if on.contains(day) {
                    item.start_slot(icon(Icon::Check, theme.foreground).size(px(12.0)))
                } else {
                    item
                }
            }),
            WEEK.map(|day| on.contains(day)),
        )
        .columns(4)
        .on_toggle(move |index, on, window, cx| toggled((WEEK[index], on), window, cx));
        let (label, name, all) = if on.is_empty() {
            ("All", "All days", WeekdaySet::ALL)
        } else {
            ("Clear", "Clear days", WeekdaySet::EMPTY)
        };
        let everything = Button::new("schedule-all-days", name)
            .variant(Variant::Ghost)
            .w_full()
            .rounded(theme.radius.small)
            .font_weight(FontWeight::NORMAL)
            .child(div().text_color(theme.muted_foreground).child(label))
            .on_click(cx.listener(move |this, _, _, cx| this.set_schedule_days(all, cx)));
        v_flex()
            .gap(theme.space(1.0))
            .child(field_label(theme, "Days"))
            .child(
                div().relative().child(days).child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .w(relative(0.25))
                        .pl(theme.space(0.75))
                        .child(everything),
                ),
            )
    }

    fn schedule_actions(&self, theme: &Theme, form: &ScheduleForm, cx: &mut Context<Self>) -> Div {
        let save = match (form.days.is_empty(), form.existing) {
            (true, true) => Button::new("schedule-remove", "Remove schedule")
                .variant(Variant::Danger)
                .on_click(cx.listener(|this, _, _, cx| this.remove_schedule(cx))),
            (no_days, _) => Button::new("schedule-save", "Save")
                .variant(Variant::Primary)
                .disabled(no_days || form.timeless(cx))
                .busy(form.checking.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.save_schedule(cx))),
        };
        h_flex()
            .justify_end()
            .gap(theme.space(1.5))
            .px(theme.space(3.0))
            .py(theme.space(2.5))
            .border_t_1()
            .border_color(theme.border)
            .child(
                Button::new("schedule-cancel", "Cancel")
                    .variant(Variant::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| this.close_schedule(cx))),
            )
            .child(save)
    }
}

fn schedule_trigger(theme: &Theme, planned: Option<Planned>, now: DateTime<Utc>) -> Button {
    let muted = theme.muted_foreground;
    let when = planned.map(|planned| schedule_text(planned.trigger, Hours::of_this_mac()));
    let next = planned.and_then(|planned| planned.next);
    let next = next.map(|next| {
        let color = match next {
            NextRun::At(_) => muted,
            NextRun::Paused | NextRun::Overdue => theme.warning,
        };
        (next_text(next, now), color)
    });
    let label = match (&when, &next) {
        (Some(when), Some((next, _))) => format!("{when} · {next}"),
        (Some(when), None) => when.clone(),
        (None, _) => "Add schedule".to_owned(),
    };
    Button::new("schedule", label)
        .variant(Variant::Ghost)
        .size(Size::Small)
        .ml(-theme.space(1.5))
        .px(theme.space(1.5))
        .rounded(theme.radius.small)
        .text_size(small(theme))
        .font_weight(FontWeight::NORMAL)
        .child(
            h_flex()
                .gap(theme.space(1.5))
                .text_color(muted)
                .child(icon(Icon::Clock, muted))
                .child(match when {
                    Some(when) => div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(when),
                    None => div().child("Add schedule"),
                })
                .children(next.map(|(next, color)| {
                    h_flex()
                        .gap(theme.space(1.5))
                        .child("·")
                        .child(div().text_color(color).child(next))
                }))
                .child(icon(Icon::ChevronDown, muted).size(px(12.0))),
        )
}

pub(super) fn note(
    theme: &Theme,
    id: &'static str,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .child(text)
}

pub(super) fn loading(theme: &Theme, id: &'static str, text: &'static str) -> Div {
    h_flex()
        .gap(theme.space(1.5))
        .child(Spinner::new((id, 0_usize)).size(px(12.0)))
        .child(note(theme, id, text).text_size(small(theme)))
}

pub(super) fn problem(
    theme: &Theme,
    id: &'static str,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    note(theme, id, text)
        .role(Role::Alert)
        .text_color(theme.destructive)
}

fn starts_at(theme: &Theme, form: &ScheduleForm, hours: Hours, cx: &App) -> Div {
    let refresh = hours.time(schedules::refresh_time(cx));
    let hint = SharedString::from(format!("Dailies refresh at {refresh}"));
    let info = Popover::new("daily-refresh")
        .trigger(
            Button::icon("refresh-info", Icon::Info, "Daily refresh time")
                .variant(Variant::Inset)
                .size(Size::Small)
                .tooltip(hint.clone()),
        )
        .placement(Placement::new(Side::Top, Align::Start))
        .width(px(172.0))
        .inset(theme.space(2.0))
        .content(move |_, _, cx| {
            note(cx.theme(), "dailies-refresh", hint.clone())
                .text_color(cx.theme().foreground)
                .text_center()
                .into_any_element()
        });
    h_flex()
        .child(field_label(theme, "Starts at"))
        .child(info)
        .child(div().ml_auto().w(px(96.0)).child(form.time.clone()))
}
