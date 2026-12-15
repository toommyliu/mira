use std::{
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};

use super::{
    Program,
    compile::{MARKER, compile, unfinished},
};
use crate::data_file;

const TRAILER: &str = "\n/* mira:builder ";
const VERSION: u32 = 1;
const EXTENSION: &str = "ts";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Opened {
    pub(crate) program: Program,
    pub(crate) edited: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ReadError {
    #[error("This script wasn't made with the builder.")]
    NotBuilt,
    #[error("This script was made with a newer Mira.")]
    Newer,
    #[error("The builder's copy of the steps in this script is damaged.")]
    Damaged,
    #[error("{0}")]
    Unreadable(String),
}

fn digest(code: &str) -> String {
    hex::encode(Sha256::digest(code.as_bytes()))
}

pub(crate) fn render(program: &Program) -> String {
    let code = compile(program).unwrap_or_else(|problems| unfinished(program, problems.len()));
    let steps = serde_json::to_string_pretty(program)
        .expect("a program serializes")
        .replace("*/", "*\\/");
    format!("{code}{TRAILER}{VERSION} {}\n{steps}\n*/\n", digest(&code))
}

pub(crate) fn parse(text: &str) -> Result<Opened, ReadError> {
    if !text.starts_with(MARKER) {
        return Err(ReadError::NotBuilt);
    }
    let at = text.rfind(TRAILER).ok_or(ReadError::Damaged)?;
    let (code, trailer) = text.split_at(at);
    let (header, steps) = trailer[TRAILER.len()..]
        .split_once('\n')
        .ok_or(ReadError::Damaged)?;
    let (version, saved) = header.split_once(' ').ok_or(ReadError::Damaged)?;
    if version.parse::<u32>().map_err(|_| ReadError::Damaged)? > VERSION {
        return Err(ReadError::Newer);
    }
    let steps = steps
        .trim_end()
        .strip_suffix("*/")
        .ok_or(ReadError::Damaged)?;
    let program = serde_json::from_str(steps).map_err(|_| ReadError::Damaged)?;
    Ok(Opened {
        program,
        edited: digest(code) != saved.trim(),
    })
}

pub(crate) fn is_built(path: &Path) -> bool {
    let mut head = [0; MARKER.len()];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok_and(|()| head == *MARKER.as_bytes())
}

pub(crate) fn read(path: &Path) -> Result<Opened, ReadError> {
    let text =
        fs::read_to_string(path).map_err(|error| ReadError::Unreadable(error.to_string()))?;
    parse(&text)
}

pub(crate) fn write(path: &Path, program: &Program) -> io::Result<()> {
    data_file::write(path, render(program).as_bytes())
}

pub(crate) fn file_name(name: &str) -> Option<String> {
    let stem: String = name
        .trim()
        .chars()
        .map(|character| match character {
            '/' | ':' | '\\' => '-',
            character if character.is_control() => ' ',
            character => character,
        })
        .collect();
    let stem = stem.trim().trim_start_matches('.').trim();
    (!stem.is_empty()).then(|| format!("{stem}.{EXTENSION}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Saved {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
}

pub(crate) fn list(folder: &Path) -> Vec<Saved> {
    fn visit(folder: &Path, saved: &mut Vec<Saved>) {
        let Ok(items) = fs::read_dir(folder) else {
            return;
        };
        for item in items.filter_map(Result::ok) {
            let path = item.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                visit(&path, saved);
            } else if path
                .extension()
                .is_some_and(|extension| extension == EXTENSION)
                && is_built(&path)
            {
                let name = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                saved.push(Saved { path, name });
            }
        }
    }
    let mut saved = Vec::new();
    visit(folder, &mut saved);
    saved.sort_by_cached_key(|saved| saved.name.to_lowercase());
    saved
}
