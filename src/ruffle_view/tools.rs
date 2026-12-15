use std::path::PathBuf;

use gpui::{App, Entity, EntityId, Global};

use super::{
    client::{self, Client},
    environment, loader_grabber, packets, script_builder,
    scripts::{self, LoadScript},
    shown_tab::Target,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    Scripts,
    Builder,
    Environment,
    LoaderGrabber,
    Packets,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = mira, no_json)]
pub(crate) struct OpenTool(pub(crate) Tool);

struct ScriptPaths {
    folder: PathBuf,
    types: PathBuf,
}

impl Global for ScriptPaths {}

impl Tool {
    pub(crate) const ALL: [Tool; 5] = [
        Tool::Scripts,
        Tool::Builder,
        Tool::Environment,
        Tool::LoaderGrabber,
        Tool::Packets,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Tool::Scripts => "Scripts",
            Tool::Builder => "Script builder",
            Tool::Environment => "Environment",
            Tool::LoaderGrabber => "Loader/grabber",
            Tool::Packets => "Packets",
        }
    }

    pub(super) fn open(self, client: Entity<Client>, target: Target, cx: &mut App) {
        match self {
            Tool::Scripts => {
                let paths = cx.global::<ScriptPaths>();
                let (folder, types) = (paths.folder.clone(), paths.types.clone());
                scripts::open(client, folder, types, target, cx);
            }
            Tool::Builder => {
                let folder = cx.global::<ScriptPaths>().folder.clone();
                script_builder::open(client, folder, target, cx);
            }
            Tool::Environment => environment::open(client, target, cx),
            Tool::LoaderGrabber => loader_grabber::open(client, target, cx),
            Tool::Packets => packets::open(client, target, cx),
        }
    }

    fn close(self, client: EntityId, cx: &mut App) {
        match self {
            Tool::Scripts => scripts::close(client, cx),
            Tool::Builder => script_builder::close(client, cx),
            Tool::Environment => environment::close(client, cx),
            Tool::LoaderGrabber => loader_grabber::close(client, cx),
            Tool::Packets => packets::close(client, cx),
        }
    }
}

pub(crate) fn init(folder: PathBuf, types: PathBuf, cx: &mut App) {
    cx.set_global(ScriptPaths { folder, types });
    cx.on_action(|_: &LoadScript, cx| cx.defer(scripts::load));
    cx.on_action(|&OpenTool(tool): &OpenTool, cx| {
        cx.defer(move |cx| {
            if let Some(client) = client::frontmost(cx) {
                tool.open(client, Target::Selected, cx);
            }
        });
    });
}

pub(super) fn close(client: EntityId, cx: &mut App) {
    for tool in Tool::ALL {
        tool.close(client, cx);
    }
}
