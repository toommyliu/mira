type Viewport = Pick<HTMLElement, "scrollHeight" | "scrollTop" | "clientHeight">;

export function createLogScroll() {
  let pausedTab: string | undefined;
  return {
    onScroll(tab: string, target: Viewport) {
      const remaining = target.scrollHeight - target.scrollTop - target.clientHeight;
      pausedTab = remaining < 24 ? undefined : tab;
    },
    follow(tab: string, target: Viewport) {
      if (pausedTab === tab) return;
      pausedTab = undefined;
      target.scrollTop = target.scrollHeight;
    },
  };
}
