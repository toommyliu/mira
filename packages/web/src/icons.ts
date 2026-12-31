import launch from "lucide-static/icons/app-window.svg?raw";
import bookmark from "lucide-static/icons/bookmark.svg?raw";
import check from "lucide-static/icons/check.svg?raw";
import down from "lucide-static/icons/chevron-down.svg?raw";
import back from "lucide-static/icons/chevron-left.svg?raw";
import up from "lucide-static/icons/chevron-up.svg?raw";
import failed from "lucide-static/icons/circle-alert.svg?raw";
import clock from "lucide-static/icons/clock.svg?raw";
import copy from "lucide-static/icons/copy.svg?raw";
import download from "lucide-static/icons/download.svg?raw";
import more from "lucide-static/icons/ellipsis.svg?raw";
import redacted from "lucide-static/icons/eye-off.svg?raw";
import visible from "lucide-static/icons/eye.svg?raw";
import grip from "lucide-static/icons/grip-vertical.svg?raw";
import overview from "lucide-static/icons/house.svg?raw";
import info from "lucide-static/icons/info.svg?raw";
import clear from "lucide-static/icons/list-x.svg?raw";
import login from "lucide-static/icons/log-in.svg?raw";
import system from "lucide-static/icons/monitor.svg?raw";
import some from "lucide-static/icons/minus.svg?raw";
import dark from "lucide-static/icons/moon.svg?raw";
import pause from "lucide-static/icons/pause.svg?raw";
import pencil from "lucide-static/icons/pencil.svg?raw";
import play from "lucide-static/icons/play.svg?raw";
import plus from "lucide-static/icons/plus.svg?raw";
import restart from "lucide-static/icons/rotate-ccw.svg?raw";
import search from "lucide-static/icons/search.svg?raw";
import server from "lucide-static/icons/server.svg?raw";
import skip from "lucide-static/icons/skip-forward.svg?raw";
import edit from "lucide-static/icons/square-pen.svg?raw";
import stop from "lucide-static/icons/square.svg?raw";
import light from "lucide-static/icons/sun.svg?raw";
import trash from "lucide-static/icons/trash.svg?raw";
import alert from "lucide-static/icons/triangle-alert.svg?raw";
import close from "lucide-static/icons/x.svg?raw";

import sidebarOpen from "../../../crates/ui/assets/icons/sidebar-open.svg?raw";
import sidebar from "../../../crates/ui/assets/icons/sidebar.svg?raw";
import spinnerArc from "../../../crates/ui/assets/icons/spinner-arc.svg?raw";
import spinnerTrack from "../../../crates/ui/assets/icons/spinner-track.svg?raw";

export const ICONS = {
  alert,
  back,
  bookmark,
  check,
  clear,
  clock,
  close,
  copy,
  dark,
  down,
  download,
  edit,
  failed,
  grip,
  info,
  launch,
  light,
  login,
  more,
  overview,
  pause,
  pencil,
  play,
  plus,
  redacted,
  restart,
  search,
  server,
  sidebar,
  sidebarOpen,
  skip,
  some,
  spinner: spinnerTrack + spinnerArc,
  stop,
  system,
  trash,
  up,
  visible,
} as const;

export type IconName = keyof typeof ICONS;
