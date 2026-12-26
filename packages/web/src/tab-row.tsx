import { Show, createMemo } from "solid-js";

import { sidebarLabel, sidebarLine } from "./facts.ts";
import type { Member } from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { StatusDot, useRemote } from "./ui.tsx";

export function TabRowLink(props: { member: Member }) {
  const remote = useRemote();
  const row = () => props.member.row;
  const line = createMemo(() => sidebarLine(row(), remote.now()));
  return (
    <a
      class="nav tab-row"
      draggable="false"
      data-status={row().status}
      ref={recoverFocus()}
      href={remote.path({ kind: "member", key: props.member.key })}
    >
      <StatusDot row={row()} />
      <span class="nav-name">{props.member.name}</span>
      <span class="tab-label tnum">{sidebarLabel(row(), remote.now())}</span>
      <span class="tab-about tnum">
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
