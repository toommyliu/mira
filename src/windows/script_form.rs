use gpui::SharedString;
use serde_json::Value as Json;

use crate::{
    domain::rooms::Rooms,
    script_inputs::{Definition, InputField, InputKind, Values, check_number, number},
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Draft {
    Text(SharedString),
    Toggle(bool),
    Choice(Option<usize>),
    Choices(Vec<bool>),
    Entries {
        entries: Vec<SharedString>,
        typing: SharedString,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct FieldDraft {
    pub(super) draft: Draft,
    pub(super) stale: Option<SharedString>,
}

impl FieldDraft {
    fn fresh(draft: Draft) -> Self {
        Self { draft, stale: None }
    }
}

pub(super) fn drafts(definition: &Definition, saved: &Values) -> Vec<FieldDraft> {
    definition
        .fields()
        .iter()
        .map(|field| match saved.get(&field.key) {
            None => FieldDraft::fresh(starting(field)),
            Some(value) => match field.check(value) {
                Ok(value) => FieldDraft::fresh(draft_of(field, &value)),
                Err(reason) => FieldDraft {
                    draft: starting(field),
                    stale: Some(format!("{}: saved value {value} {reason}", field.label).into()),
                },
            },
        })
        .collect()
}

pub(super) fn starting(field: &InputField) -> Draft {
    match field.initial() {
        Some(value) => draft_of(field, &value),
        None => match &field.kind {
            InputKind::Select { .. } => Draft::Choice(None),
            _ => Draft::Text(SharedString::default()),
        },
    }
}

fn draft_of(field: &InputField, value: &Json) -> Draft {
    match (&field.kind, value) {
        (InputKind::Boolean { .. }, Json::Bool(on)) => Draft::Toggle(*on),
        (InputKind::Select { options, .. }, Json::String(choice)) => {
            Draft::Choice(options.iter().position(|option| option == choice))
        }
        (InputKind::MultiSelect { options, .. }, Json::Array(chosen)) => Draft::Choices(
            options
                .iter()
                .map(|option| chosen.iter().any(|item| item.as_str() == Some(option)))
                .collect(),
        ),
        (InputKind::MultiText { .. }, Json::Array(entries)) => Draft::Entries {
            entries: entries
                .iter()
                .filter_map(Json::as_str)
                .map(|entry| SharedString::from(entry.to_owned()))
                .collect(),
            typing: SharedString::default(),
        },
        (_, Json::String(text)) => Draft::Text(text.clone().into()),
        (_, Json::Number(value)) => Draft::Text(
            value
                .as_f64()
                .map_or_else(|| value.to_string(), |value| value.to_string())
                .into(),
        ),
        (_, value) => Draft::Text(value.to_string().into()),
    }
}

pub(super) fn value(field: &InputField, draft: &Draft) -> Result<Json, SharedString> {
    let label = &field.label;
    let missing = || SharedString::from(format!("Enter {label}"));
    match (&field.kind, draft) {
        (InputKind::Text { required, .. }, Draft::Text(text)) => {
            if *required && text.trim().is_empty() {
                Err(missing())
            } else {
                Ok(Json::from(text.as_ref()))
            }
        }
        (
            InputKind::Number {
                integer, min, max, ..
            },
            Draft::Text(text),
        ) => {
            let parsed = parse_number(text).ok_or_else(|| {
                SharedString::from(if *integer {
                    format!("{label} needs a whole number")
                } else {
                    format!("Enter a number for {label}")
                })
            })?;
            check_number(parsed, *integer, *min, *max)
                .map_err(|reason| SharedString::from(format!("{label} {reason}")))?;
            Ok(number(parsed))
        }
        (InputKind::MultiText { required, .. }, Draft::Entries { entries, typing }) => {
            let entries = with_entries(entries.clone(), entries.len(), typing);
            if *required && entries.is_empty() {
                Err(missing())
            } else {
                Ok(Json::from(
                    entries.iter().map(SharedString::as_ref).collect::<Vec<_>>(),
                ))
            }
        }
        (InputKind::Boolean { .. }, Draft::Toggle(on)) => Ok(Json::from(*on)),
        (InputKind::Select { options, .. }, Draft::Choice(choice)) => choice
            .and_then(|index| options.get(index))
            .map(|option| Json::from(option.as_str()))
            .ok_or_else(|| format!("Choose {label}").into()),
        (InputKind::MultiSelect { options, .. }, Draft::Choices(chosen)) => Ok(Json::from(
            options
                .iter()
                .zip(chosen)
                .filter(|(_, chosen)| **chosen)
                .map(|(option, _)| option.as_str())
                .collect::<Vec<_>>(),
        )),
        _ => Err(missing()),
    }
}

pub(super) fn error(field: &InputField, draft: &FieldDraft) -> Option<SharedString> {
    draft
        .stale
        .clone()
        .or_else(|| value(field, &draft.draft).err())
}

pub(super) fn values(definition: &Definition, drafts: &[FieldDraft]) -> Option<Values> {
    definition
        .fields()
        .iter()
        .zip(drafts)
        .map(|(field, draft)| Some((field.key.clone(), usable(field, draft)?)))
        .collect()
}

pub(super) fn usable(field: &InputField, draft: &FieldDraft) -> Option<Json> {
    match draft.stale {
        Some(_) => None,
        None => value(field, &draft.draft).ok(),
    }
}

pub(super) fn with_entries(
    mut entries: Vec<SharedString>,
    mut at: usize,
    text: &str,
) -> Vec<SharedString> {
    for entry in text.split(',').map(str::trim) {
        if !entry.is_empty() && !entries.iter().any(|known| known == entry) {
            entries.insert(at, entry.to_owned().into());
            at += 1;
        }
    }
    entries
}

fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty() && fraction.is_empty() || !plain(whole) || !plain(fraction) {
        return None;
    }
    text.parse().ok().filter(|value: &f64| value.is_finite())
}

pub(super) fn shown(field: Option<&InputField>, value: &Json) -> SharedString {
    match value {
        Json::Bool(true) => "On".into(),
        Json::Bool(false) => "Off".into(),
        Json::String(text)
            if text.is_empty()
                && field.is_none_or(|field| matches!(field.kind, InputKind::Text { .. })) =>
        {
            "Empty".into()
        }
        Json::String(text) => text.clone().into(),
        Json::Array(items) if items.is_empty() => "None".into(),
        Json::Array(items) => items
            .iter()
            .filter_map(Json::as_str)
            .collect::<Vec<_>>()
            .join(", ")
            .into(),
        value => value.to_string().into(),
    }
}

pub(super) fn rows(
    definition: Option<&Definition>,
    values: &Values,
) -> Vec<(SharedString, SharedString)> {
    if let Some(definition) = definition {
        let labeled: Vec<_> = definition
            .fields()
            .iter()
            .filter_map(|field| {
                let value = values.get(&field.key)?;
                Some((field.label.clone().into(), shown(Some(field), value)))
            })
            .collect();
        if labeled.len() == values.len() {
            return labeled;
        }
    }
    values
        .iter()
        .map(|(key, value)| (key.clone().into(), shown(None, value)))
        .collect()
}

pub(super) const ROOM_NOTE: &str = "1,001 to 99,999. Leave empty for a random room on each join.";

pub(super) fn room_text(rooms: Rooms) -> String {
    match rooms {
        Rooms::Private { room: Some(room) } => room.get().to_string(),
        Rooms::Public | Rooms::Private { room: None } => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::script_inputs::extract;

    fn definition() -> Definition {
        extract(
            "hunt.ts",
            Path::new("hunt.ts"),
            r#"export const inputs = {
              monster: { type: "string", label: "Monster", required: true, default: "Frogzard" },
              kills: { type: "number", label: "Kills", integer: true, min: 1 },
              rate: { type: "number", label: "Rate", default: 0.5 },
              potions: { type: "boolean", label: "Potions" },
              day: { type: "select", label: "Day", options: ["All", "Class"] },
              buy: { type: "select", label: "Buy", options: ["A", "B", "C"], multiple: true, default: ["C"] },
            };"#,
        )
        .unwrap()
        .inputs
        .unwrap()
        .unwrap()
    }

    fn saved(value: Json) -> Values {
        value.as_object().unwrap().clone()
    }

    fn errors(definition: &Definition, drafts: &[FieldDraft]) -> Vec<Option<SharedString>> {
        definition
            .fields()
            .iter()
            .zip(drafts)
            .map(|(field, draft)| error(field, draft))
            .collect()
    }

    #[test]
    fn a_new_form_starts_from_defaults_and_needs_the_fields_without_one() {
        let definition = definition();
        let drafts = drafts(&definition, &Values::new());
        assert_eq!(
            drafts
                .iter()
                .map(|draft| draft.draft.clone())
                .collect::<Vec<_>>(),
            vec![
                Draft::Text("Frogzard".into()),
                Draft::Text("".into()),
                Draft::Text("0.5".into()),
                Draft::Toggle(false),
                Draft::Choice(None),
                Draft::Choices(vec![false, false, true]),
            ]
        );
        assert_eq!(
            errors(&definition, &drafts),
            vec![
                None,
                Some("Kills needs a whole number".into()),
                None,
                None,
                Some("Choose Day".into()),
                None
            ]
        );
        assert_eq!(values(&definition, &drafts), None);
    }

    #[test]
    fn a_filled_form_produces_the_values_a_run_receives() {
        let definition = definition();
        let mut drafts = drafts(&definition, &Values::new());
        drafts[1].draft = Draft::Text(" 12 ".into());
        drafts[2].draft = Draft::Text("-.25".into());
        drafts[4].draft = Draft::Choice(Some(1));
        drafts[5].draft = Draft::Choices(vec![true, false, true]);
        assert_eq!(
            values(&definition, &drafts),
            Some(saved(json!({
                "monster": "Frogzard",
                "kills": 12,
                "rate": -0.25,
                "potions": false,
                "day": "Class",
                "buy": ["A", "C"],
            })))
        );
        for (text, expected) in [
            ("1.5", "Kills must be a whole number"),
            ("0", "Kills must be at least 1"),
            ("1e3", "Kills needs a whole number"),
            ("NaN", "Kills needs a whole number"),
            ("five", "Kills needs a whole number"),
        ] {
            drafts[1].draft = Draft::Text(text.into());
            assert_eq!(
                error(&definition.fields()[1], &drafts[1]),
                Some(expected.into()),
                "{text}"
            );
        }
        drafts[0].draft = Draft::Text("  ".into());
        assert_eq!(
            error(&definition.fields()[0], &drafts[0]),
            Some("Enter Monster".into())
        );
    }

    #[test]
    fn saved_values_that_no_longer_fit_block_the_form_instead_of_using_defaults() {
        let definition = definition();
        let drafts = drafts(
            &definition,
            &saved(
                json!({ "kills": 0, "rate": 0.0000001, "day": "Gold", "buy": ["B"], "potions": true, "gone": 1 }),
            ),
        );
        assert_eq!(drafts[2].draft, Draft::Text("0.0000001".into()));
        assert_eq!(drafts[1].draft, Draft::Text("".into()));
        assert_eq!(drafts[3].draft, Draft::Toggle(true));
        assert_eq!(drafts[5].draft, Draft::Choices(vec![false, true, false]));
        assert_eq!(
            errors(&definition, &drafts),
            vec![
                None,
                Some("Kills: saved value 0 must be at least 1".into()),
                None,
                None,
                Some("Day: saved value \"Gold\" isn't one of the options".into()),
                None
            ]
        );
        assert_eq!(values(&definition, &drafts), None);
    }

    #[test]
    fn a_list_of_text_counts_what_is_typed_and_drops_blanks_and_repeats() {
        let definition = extract(
            "hunt.ts",
            Path::new("hunt.ts"),
            r#"export const inputs = {
              maps: { type: "string", label: "Maps", multiple: true, required: true },
            };"#,
        )
        .unwrap()
        .inputs
        .unwrap()
        .unwrap();
        let field = &definition.fields()[0];
        let entries = |entries: &[&str], typing: &str| FieldDraft {
            draft: Draft::Entries {
                entries: entries.iter().map(|&entry| entry.into()).collect(),
                typing: typing.into(),
            },
            stale: None,
        };
        let fresh = drafts(&definition, &Values::new());
        assert_eq!(fresh, vec![entries(&[], "")]);
        assert_eq!(error(field, &fresh[0]), Some("Enter Maps".into()));
        assert_eq!(
            values(
                &definition,
                &[entries(&["lair"], " battleon, , lair,yulgar ")]
            ),
            Some(saved(json!({ "maps": ["lair", "battleon", "yulgar"] })))
        );
        assert_eq!(
            with_entries(vec!["a".into(), "c".into()], 1, "b, c, d"),
            ["a", "b", "d", "c"].map(SharedString::from)
        );
        let stale = drafts(&definition, &saved(json!({ "maps": ["lair", "lair"] })));
        assert_eq!(
            error(field, &stale[0]),
            Some("Maps: saved value [\"lair\",\"lair\"] lists \"lair\" twice".into())
        );
        assert_eq!(
            rows(
                Some(&definition),
                &saved(json!({ "maps": ["lair", "yulgar"] }))
            ),
            [("Maps".into(), "lair, yulgar".into())]
        );
    }

    #[test]
    fn a_queued_script_shows_a_readable_copy_of_its_values() {
        let definition = definition();
        assert_eq!(
            rows(Some(&definition), &saved(json!({"retired": 7}))),
            [("retired".into(), "7".into())]
        );
        let values = saved(json!({
            "monster": "Frogzard",
            "kills": 12,
            "rate": 0.5,
            "potions": true,
            "day": "All",
            "buy": [],
        }));
        assert_eq!(
            rows(Some(&definition), &values),
            [
                ("Monster", "Frogzard"),
                ("Kills", "12"),
                ("Rate", "0.5"),
                ("Potions", "On"),
                ("Day", "All"),
                ("Buy", "None"),
            ]
            .map(|(label, value)| (label.into(), value.into()))
        );
    }
}
