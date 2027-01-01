use gpui::{App, Hsla, IntoElement, RenderOnce, Styled as _, Svg, Window, px, svg};

use crate::Tone;

#[derive(Clone, Copy, PartialEq, Eq, Debug, IntoElement)]
pub enum Icon {
    AppWindow,
    ArrowDown,
    ArrowDownToLine,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowUpRight,
    Bell,
    BellRing,
    Bookmark,
    Check,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    CircleAlert,
    CircleDot,
    Clock,
    Copy,
    FilePlus2,
    FlaskConical,
    GalleryVerticalEnd,
    Pencil,
    LoaderCircle,
    Circle,
    CircleStop,
    Download,

    CircleCheck,
    Ellipsis,
    Eye,
    EyeOff,
    GripVertical,
    House,
    Info,
    Keyboard,
    LayoutGrid,
    ListX,
    LogIn,
    LoginKey,
    Pause,
    Minus,
    MonitorSmartphone,
    Palette,
    Play,
    Plus,
    RefreshCw,
    RotateCcw,
    RotateCw,
    Search,
    Server,
    Settings,
    Sidebar,
    SidebarOpen,
    SkipForward,
    Square,
    SquarePen,
    Trash,
    TriangleAlert,
    X,
}

impl Icon {
    pub(super) fn of(tone: Tone) -> Self {
        match tone {
            Tone::Neutral | Tone::Accent => Icon::Info,
            Tone::Success => Icon::CircleCheck,
            Tone::Warning | Tone::Attention => Icon::TriangleAlert,
            Tone::Danger => Icon::CircleAlert,
        }
    }

    pub(super) fn path(self) -> &'static str {
        match self {
            Icon::AppWindow => "icons/app-window.svg",
            Icon::ArrowDown => "icons/arrow-down.svg",
            Icon::ArrowDownToLine => "icons/arrow-down-to-line.svg",
            Icon::ArrowLeft => "icons/arrow-left.svg",
            Icon::ArrowRight => "icons/arrow-right.svg",
            Icon::ArrowUp => "icons/arrow-up.svg",
            Icon::ArrowUpRight => "icons/arrow-up-right.svg",
            Icon::Bell => "icons/bell.svg",
            Icon::BellRing => "icons/bell-ring.svg",
            Icon::Bookmark => "icons/bookmark.svg",
            Icon::Check => "icons/check.svg",
            Icon::ChevronDown => "icons/chevron-down.svg",
            Icon::ChevronLeft => "icons/chevron-left.svg",
            Icon::ChevronRight => "icons/chevron-right.svg",
            Icon::ChevronUp => "icons/chevron-up.svg",
            Icon::CircleDot => "icons/circle-dot.svg",
            Icon::Clock => "icons/clock.svg",
            Icon::Copy => "icons/copy.svg",
            Icon::FilePlus2 => "icons/file-plus-2.svg",
            Icon::FlaskConical => "icons/flask-conical.svg",
            Icon::GalleryVerticalEnd => "icons/gallery-vertical-end.svg",
            Icon::Pencil => "icons/pencil.svg",
            Icon::LoaderCircle => "icons/loader-circle.svg",
            Icon::Circle => "icons/circle.svg",
            Icon::CircleStop => "icons/circle-stop.svg",
            Icon::CircleAlert => "icons/circle-alert.svg",
            Icon::CircleCheck => "icons/circle-check.svg",
            Icon::Ellipsis => "icons/ellipsis.svg",
            Icon::Download => "icons/download.svg",
            Icon::Eye => "icons/eye.svg",
            Icon::EyeOff => "icons/eye-off.svg",
            Icon::GripVertical => "icons/grip-vertical.svg",
            Icon::House => "icons/house.svg",
            Icon::Info => "icons/info.svg",
            Icon::Keyboard => "icons/keyboard.svg",
            Icon::LayoutGrid => "icons/layout-grid.svg",
            Icon::ListX => "icons/list-x.svg",
            Icon::LogIn => "icons/log-in.svg",
            Icon::LoginKey => "icons/login-key.svg",
            Icon::Pause => "icons/pause.svg",
            Icon::Minus => "icons/minus.svg",
            Icon::MonitorSmartphone => "icons/monitor-smartphone.svg",
            Icon::Palette => "icons/palette.svg",
            Icon::Play => "icons/play.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::RefreshCw => "icons/refresh-cw.svg",
            Icon::RotateCcw => "icons/rotate-ccw.svg",
            Icon::RotateCw => "icons/rotate-cw.svg",
            Icon::Search => "icons/search.svg",
            Icon::Server => "icons/server.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::Sidebar => "icons/sidebar.svg",
            Icon::SidebarOpen => "icons/sidebar-open.svg",
            Icon::SkipForward => "icons/skip-forward.svg",
            Icon::Square => "icons/square.svg",
            Icon::SquarePen => "icons/square-pen.svg",
            Icon::Trash => "icons/trash.svg",
            Icon::TriangleAlert => "icons/triangle-alert.svg",
            Icon::X => "icons/x.svg",
        }
    }

    pub fn for_key(key: &str) -> Option<Icon> {
        match key {
            "↑" => Some(Icon::ArrowUp),
            "↓" => Some(Icon::ArrowDown),
            "←" => Some(Icon::ArrowLeft),
            "→" => Some(Icon::ArrowRight),
            _ => None,
        }
    }
}

pub fn icon(icon: Icon, color: Hsla) -> Svg {
    svg()
        .path(icon.path())
        .flex_none()
        .size(px(14.0))
        .text_color(color)
}

pub fn small_icon(icon: Icon, color: Hsla) -> Svg {
    self::icon(icon, color).size(px(10.0))
}

impl RenderOnce for Icon {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        icon(self, window.text_style().color)
    }
}
