use std::path::PathBuf;

use gpui::{App, Entity, EntityId, Global};

use super::{
    client::{self, Client},
    environment, loader_grabber, packets,
    scripts::{self, LoadScript},
    shown_tab::{self, ToolTarget},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    Scripts,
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
    pub(crate) const ALL: [Tool; 4] = [
        Tool::Scripts,
        Tool::Environment,
        Tool::LoaderGrabber,
        Tool::Packets,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Tool::Scripts => "Scripts",
            Tool::Environment => "Environment",
            Tool::LoaderGrabber => "Loader/grabber",
            Tool::Packets => "Packets",
        }
    }

    pub(super) fn open(self, client: Entity<Client>, target: ToolTarget, cx: &mut App) {
        match self {
            Tool::Scripts => {
                let paths = cx.global::<ScriptPaths>();
                let (folder, types) = (paths.folder.clone(), paths.types.clone());
                scripts::open(client, folder, types, target, cx);
            }
            Tool::Environment => environment::open(client, target, cx),
            Tool::LoaderGrabber => loader_grabber::open(client, target, cx),
            Tool::Packets => packets::open(client, target, cx),
        }
    }

    fn close(self, client: EntityId, cx: &mut App) {
        match self {
            Tool::Scripts => shown_tab::close::<scripts::ScriptsWindow>(client, cx),
            Tool::Environment => shown_tab::close::<environment::Environment>(client, cx),
            Tool::LoaderGrabber => shown_tab::close::<loader_grabber::LoaderGrabber>(client, cx),
            Tool::Packets => shown_tab::close::<packets::Packets>(client, cx),
        }
    }

    fn follow(self, from: EntityId, to: Entity<Client>, moved: Vec<EntityId>, cx: &mut App) {
        let follow = match self {
            Tool::Scripts => shown_tab::follow::<scripts::ScriptsWindow>,
            Tool::Environment => shown_tab::follow::<environment::Environment>,
            Tool::LoaderGrabber => shown_tab::follow::<loader_grabber::LoaderGrabber>,
            Tool::Packets => shown_tab::follow::<packets::Packets>,
        };
        follow(from, to, moved, cx);
    }
}

pub(crate) fn init(folder: PathBuf, types: PathBuf, cx: &mut App) {
    cx.set_global(ScriptPaths { folder, types });
    cx.on_action(|_: &LoadScript, cx| cx.defer(scripts::load));
    cx.on_action(|&OpenTool(tool): &OpenTool, cx| {
        cx.defer(move |cx| {
            if let Some(client) = client::frontmost(cx) {
                tool.open(client, ToolTarget::Selected, cx);
            }
        });
    });
}

pub(super) fn follow(from: EntityId, to: &Entity<Client>, moved: &[EntityId], cx: &mut App) {
    for tool in Tool::ALL {
        tool.follow(from, to.clone(), moved.to_vec(), cx);
    }
}

pub(super) fn close(client: EntityId, cx: &mut App) {
    for tool in Tool::ALL {
        tool.close(client, cx);
    }
}
