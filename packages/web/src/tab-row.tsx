import { Show } from "solid-js";

import { sidebarLabel, sidebarLine } from "./facts.ts";
import type { Member } from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { hashOf } from "./route.ts";
import { StatusDot, useRemote } from "./ui.tsx";

export function TabRowLink(props: {
  member: Member;
  current?: "page" | undefined;
  next?: (gone: HTMLElement) => HTMLElement | null;
}) {
  const remote = useRemote();
  const row = () => props.member.row;
  const line = () => sidebarLine(row());
  return (
    <a
      class="nav tab-row"
      data-status={row().status ?? undefined}
      ref={recoverFocus((gone) => props.next?.(gone))}
      href={hashOf({ kind: "member", key: props.member.key })}
      aria-current={props.current}
    >
      <StatusDot row={row()} />
      <span class="tab-line">
        <span class="nav-name">{props.member.name}</span>
        <span class="tab-label tnum">{sidebarLabel(row(), remote.now())}</span>
      </span>
      <span class="tab-line tab-about tnum">
        <Show when={line().script}>{(script) => <span class="tab-script">{script()}</span>}</Show>
        <Show when={line().script !== null && line().detail !== null}>
          <span class="sep" aria-hidden="true">
            ·
          </span>
        </Show>
        <Show when={line().detail}>{(detail) => <span class="tab-detail">{detail()}</span>}</Show>
      </span>
    </a>
  );
}
