use std::{collections::HashSet, sync::LazyLock};

use gpui::{
    AnyWindowHandle, App, Bounds, Entity, HeadlessAppContext, Pixels, Render, Size, Window, point,
    px,
};
use mira_ui::ActiveTheme as _;
use serde::Deserialize;

use super::{LaunchNotice, dotnet};
use crate::{packages::dotnet::RuntimeState, tabs::queue::QueuedJobId};

static CATALOG: LazyLock<Vec<Capture>> = LazyLock::new(|| {
    #[derive(Deserialize)]
    struct Catalog {
        toasts: Vec<serde_json::Value>,
    }
    let catalog: Catalog =
        serde_json::from_str(include_str!("../../scripts/toasts/catalog.json")).unwrap();
    catalog
        .toasts
        .into_iter()
        .filter(|toast| toast.get("web").is_none())
        .map(|toast| serde_json::from_value(toast).expect("a toast in the catalog"))
        .collect()
});

#[derive(Deserialize)]
struct Capture {
    id: String,
    contexts: Vec<String>,
    raise: Vec<Raise>,
    #[serde(default)]
    pose: Pose,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Pose {
    #[default]
    Rest,
    Expanded,
    HoverAction,
    HoverDismiss,
    FocusCard,
    FocusAction,
    FocusDismiss,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(super) enum Raise {
    Checking,
    Downloading {
        received: u64,
        total: u64,
    },
    Verifying,
    Extracting,
    DotnetFailed(String),
    Restarting {
        accounts: usize,
        skipped: Option<String>,
    },
    RestartFailed {
        title: String,
        body: Option<String>,
    },
    Unsaved {
        app: bool,
        accounts: bool,
    },
    Install(Install),
    Export {
        os_error: i32,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Install {
    Installing,
    Cancelling,
    Busy,
    Installed(String),
    AlreadyInstalled,
    Cancelled,
    Failed(String),
}

impl Raise {
    fn cards(&self) -> usize {
        match self {
            Self::Install(Install::Busy) => 2,
            _ => 1,
        }
    }

    pub(super) fn publish(&'static self, cx: &mut App) {
        let state = match self {
            Self::Checking => RuntimeState::Checking,
            &Self::Downloading { received, total } => RuntimeState::Downloading { received, total },
            Self::Verifying => RuntimeState::Verifying,
            Self::Extracting => RuntimeState::Extracting,
            Self::DotnetFailed(reason) => RuntimeState::Failed(reason.clone()),
            Self::Restarting { accounts, skipped } => {
                let jobs: HashSet<_> = (0..*accounts).map(|_| QueuedJobId::next()).collect();
                return LaunchNotice::restarting(*accounts, jobs, skipped.clone(), cx);
            }
            Self::RestartFailed { title, body } => {
                return LaunchNotice::failed(title, body.as_deref(), cx);
            }
            Self::Unsaved { .. } | Self::Install(_) | Self::Export { .. } => {
                panic!("{self:?} belongs to one window")
            }
        };
        dotnet::test_runtime(RuntimeState::Idle, cx).send_replace(state);
    }
}

pub(super) fn shoot<V: Render + 'static>(
    context: &str,
    size: Size<Pixels>,
    build: impl Fn(&'static [Raise], &mut Window, &mut App) -> Entity<V>,
) {
    let captures = CATALOG
        .iter()
        .filter(|capture| capture.contexts.iter().any(|each| each == context));
    for capture in captures {
        let name = format!("toast@{}@{context}", capture.id);
        let cards = std::cell::RefCell::new(Vec::new());
        let written = mira_ui::snapshot_with(
            &name,
            size,
            |window, cx| {
                LaunchNotice::dismiss(cx);
                build(&capture.raise, window, cx)
            },
            |cx, window| {
                cx.advance_clock(std::time::Duration::from_secs(1));
                dotnet::Notice::measure(cx, window);
                let resting = card_bounds(cx, window);
                pose(capture.pose, resting[0], cx, window);
                dotnet::Notice::measure(cx, window);
                let shown = card_bounds(cx, window);
                let raised: usize = capture.raise.iter().map(Raise::cards).sum();
                assert_eq!(shown.len(), raised.min(3), "{name} shows other toasts");
                cards.replace(shown);
            },
        );
        let cards: Vec<_> = cards
            .take()
            .into_iter()
            .map(|card| [card.left(), card.top(), card.size.width, card.size.height])
            .map(|sides| sides.map(Pixels::as_f32))
            .collect();
        let layout = serde_json::json!({
            "window": [size.width.as_f32(), size.height.as_f32()],
            "cards": cards,
        });
        let path = written[0].with_file_name(format!("{name}.json"));
        std::fs::write(path, layout.to_string()).unwrap();
    }
}

fn pose(pose: Pose, card: Bounds<Pixels>, cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let corner = |from_right: f32| {
        (
            card.right().as_f32() - from_right,
            card.top().as_f32() + 21.0,
        )
    };
    let hover = |(x, y): (f32, f32), cx: &mut HeadlessAppContext| mira_ui::hover(cx, window, x, y);
    match pose {
        Pose::Rest => {}
        Pose::Expanded => hover((card.center().x.as_f32(), card.center().y.as_f32()), cx),
        Pose::HoverAction => hover(corner(70.0), cx),
        Pose::HoverDismiss => hover(corner(25.0), cx),
        Pose::FocusCard => mira_ui::press_keys(cx, window, &["f6"]),
        Pose::FocusAction => mira_ui::press_keys(cx, window, &["f6", "tab"]),
        Pose::FocusDismiss => mira_ui::press_keys(cx, window, &["f6", "tab", "tab"]),
    }
}

fn card_bounds(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Vec<Bounds<Pixels>> {
    cx.update_window(window, |_, window, cx| {
        let scale = window.scale_factor();
        let radius = cx.theme().radius.control;
        let fill = gpui::Background::from(cx.theme().popover);
        let viewport = window.viewport_size();
        let mut cards: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                quad.background == fill && quad.corner_radii.top_left == radius.scale(scale)
            })
            .map(|quad| {
                let bounds = quad.bounds.map(|side| px(side.as_f32() / scale));
                bounds.intersect(&Bounds::new(point(px(0.0), px(0.0)), viewport))
            })
            .collect();
        cards.reverse();
        cards.dedup();
        assert!(!cards.is_empty(), "no toast is on screen");
        cards
    })
    .unwrap()
}
