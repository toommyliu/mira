import check from "lucide-static/icons/check.svg?raw";
import down from "lucide-static/icons/chevron-down.svg?raw";
import back from "lucide-static/icons/chevron-left.svg?raw";
import up from "lucide-static/icons/chevron-up.svg?raw";
import failed from "lucide-static/icons/circle-alert.svg?raw";
import clock from "lucide-static/icons/clock.svg?raw";
import copy from "lucide-static/icons/copy.svg?raw";
import download from "lucide-static/icons/download.svg?raw";
import folder from "lucide-static/icons/folder.svg?raw";
import overview from "lucide-static/icons/house.svg?raw";
import system from "lucide-static/icons/monitor.svg?raw";
import dark from "lucide-static/icons/moon.svg?raw";
import plus from "lucide-static/icons/plus.svg?raw";
import search from "lucide-static/icons/search.svg?raw";
import skip from "lucide-static/icons/skip-forward.svg?raw";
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
  check,
  clock,
  close,
  copy,
  dark,
  down,
  download,
  failed,
  folder,
  light,
  overview,
  plus,
  search,
  sidebar,
  sidebarOpen,
  skip,
  spinner: spinnerTrack + spinnerArc,
  system,
  trash,
  up,
} as const;

export type IconName = keyof typeof ICONS;
