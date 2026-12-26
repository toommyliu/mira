use std::sync::Arc;

use gpui::SharedString;

#[derive(Debug, PartialEq)]
pub(crate) enum Note {
    Heading(SharedString),
    Item(Option<SharedString>, SharedString),
}

#[derive(Clone)]
pub(crate) struct Notes {
    pub(crate) summary: Option<SharedString>,
    pub(crate) items: Arc<[Note]>,
    pub(crate) after: Option<SharedString>,
}

impl Notes {
    pub(crate) fn parse(text: &str) -> Self {
        let mut summary = Vec::new();
        let mut items = Vec::new();
        let mut after = Vec::new();
        for line in text
            .lines()
            .map(str::trim)
            .take_while(|line| !line.starts_with("<details"))
            .filter(|line| !line.is_empty())
        {
            if let Some(heading) = line.strip_prefix('#') {
                items.push(Note::Heading(
                    heading.trim_start_matches('#').trim().to_owned().into(),
                ));
            } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
                let (lead, text) = match item
                    .strip_prefix("**")
                    .and_then(|rest| rest.split_once("**"))
                {
                    Some((lead, text)) => (Some(lead.to_owned().into()), text.trim()),
                    None => (None, item),
                };
                items.push(Note::Item(lead, text.to_owned().into()));
            } else if items.is_empty() {
                summary.push(line);
            } else {
                after.push(line);
            }
        }
        Self {
            summary: (!summary.is_empty()).then(|| summary.join(" ").into()),
            items: items.into(),
            after: (!after.is_empty()).then(|| after.join(" ").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_keep_their_sections_and_stop_at_the_full_changelog() {
        let notes = Notes::parse(
            "Faster updates.\n\n### New\n* **Sidebar.** Click to download.\n\n## Bugfixes and improvements\n- Fixes a crash.\n\nThanks for testing.\n\n<details>\n<summary>Full changelog</summary>\n\n- feat: everything (abc)\n</details>\n",
        );
        assert_eq!(notes.summary.as_deref(), Some("Faster updates."));
        assert_eq!(notes.after.as_deref(), Some("Thanks for testing."));
        assert_eq!(
            *notes.items,
            [
                Note::Heading("New".into()),
                Note::Item(Some("Sidebar.".into()), "Click to download.".into()),
                Note::Heading("Bugfixes and improvements".into()),
                Note::Item(None, "Fixes a crash.".into()),
            ]
        );
    }
}
