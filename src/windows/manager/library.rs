use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui::SharedString;

use crate::tabs::script_catalog::{LibraryEntry, LibrarySnapshot};

pub(super) struct Folder<'a> {
    pub(super) name: Option<SharedString>,
    pub(super) entries: Vec<&'a LibraryEntry>,
}

pub(super) fn folders<'a>(entries: impl IntoIterator<Item = &'a LibraryEntry>) -> Vec<Folder<'a>> {
    let mut folders: Vec<Folder> = Vec::new();
    for entry in entries {
        match folders
            .iter_mut()
            .find(|folder| folder.name == entry.folder)
        {
            Some(folder) => folder.entries.push(entry),
            None => folders.push(Folder {
                name: entry.folder.clone(),
                entries: vec![entry],
            }),
        }
    }
    folders.sort_by_key(|folder| folder.name.is_some());
    folders
}

pub(super) fn search<'a>(library: &'a LibrarySnapshot, query: &str) -> Vec<&'a LibraryEntry> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let found = |entry: &&LibraryEntry| words.iter().all(|word| entry.matches(word));
    library.entries.iter().filter(found).collect()
}

#[derive(Default)]
pub(super) struct Twins(HashMap<PathBuf, SharedString>);

impl Twins {
    pub(super) fn of(library: &LibrarySnapshot) -> Self {
        let spot = |entry: &LibraryEntry| (entry.folder.clone(), entry.name.clone());
        let mut owners = HashMap::new();
        for entry in &library.entries {
            let (first, shared) = owners.entry(spot(entry)).or_insert((entry.source, false));
            *shared |= *first != entry.source;
        }
        let shared = library
            .entries
            .iter()
            .filter(|entry| owners[&spot(entry)].1);
        Self(
            shared
                .filter_map(|entry| {
                    let source = library.sources.get(entry.source?)?;
                    Some((entry.path.clone(), SharedString::from(source.name.clone())))
                })
                .collect(),
        )
    }

    pub(super) fn source(&self, script: &Path) -> Option<&SharedString> {
        self.0.get(script)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        scripting::catalog::{CatalogEntry, ScriptSource, SourceKind},
        tabs::script_catalog::ScriptCatalog,
    };

    fn library(entries: Vec<CatalogEntry>, cx: &mut gpui::TestAppContext) -> Arc<LibrarySnapshot> {
        let skua = ScriptSource {
            root: "/s".into(),
            name: "Skua".into(),
            kind: SourceKind::Folder,
            problem: None,
        };
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::default());
            ScriptCatalog::supply(vec![skua], entries, cx);
            ScriptCatalog::latest(cx).unwrap()
        })
    }

    fn entry(name: &str, folder: Option<&str>, tags: &[&str]) -> CatalogEntry {
        CatalogEntry {
            path: format!("/s/{name}.ts").into(),
            name: name.into(),
            description: None,
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            folder: folder.map(str::to_owned),
            source: None,
        }
    }

    #[gpui::test]
    fn scripts_outside_a_folder_come_before_the_folders(cx: &mut gpui::TestAppContext) {
        let library = library(
            vec![
                entry("Hunt", Some("farming"), &[]),
                entry("Bank", None, &[]),
                entry("Warlord", Some("farming"), &[]),
            ],
            cx,
        );
        let folders: Vec<(Option<String>, Vec<String>)> = folders(&library.entries)
            .into_iter()
            .map(|folder| {
                let names = folder.entries.iter().map(|entry| entry.name.to_string());
                (folder.name.map(String::from), names.collect())
            })
            .collect();
        assert_eq!(
            folders,
            [
                (None, vec!["Bank".into()]),
                (
                    Some("farming".into()),
                    vec!["Hunt".into(), "Warlord".into()]
                ),
            ]
        );
    }

    #[gpui::test]
    fn a_search_finds_a_script_by_every_word_in_any_order(cx: &mut gpui::TestAppContext) {
        let from_skua = CatalogEntry {
            source: Some(0),
            ..entry("Hunt Ultra", Some("bosses"), &["daily"])
        };
        let library = library(vec![from_skua, entry("Bank", None, &[])], cx);
        let found = |query: &str| -> Vec<String> {
            let found = search(&library, query);
            found.iter().map(|entry| entry.name.to_string()).collect()
        };
        assert_eq!(found(" "), ["Hunt Ultra", "Bank"]);
        for query in ["ultra hunt", "DAILY bosses", " hunt  "] {
            assert_eq!(found(query), ["Hunt Ultra"], "{query:?}");
        }
        assert!(found("hunt bank").is_empty());
        assert!(found("skua").is_empty());
    }
}
