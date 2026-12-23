import { Button } from "@ui-sdk/solid/button";
import { Match, Show, Switch, createSignal, lazy, onCleanup } from "solid-js";

import { SESSION, type Session, pair, savedSession } from "./api.ts";

const Dashboard = lazy(() => import("./shell.tsx"), { export: "Dashboard" });

function takeGrant(): string | null {
  if (location.pathname !== "/pair") return null;
  const grant = location.hash.slice(1);
  history.replaceState(null, "", "/");
  return grant === "" ? null : grant;
}

export function App() {
  const [session, setSession] = createSignal(savedSession());
  const [grant, setGrant] = createSignal(takeGrant());
  const [notice, setNotice] = createSignal<string | null>(null);
  const adopt = () => {
    const saved = savedSession();
    if (saved === null || saved.token === session()?.token) return false;
    setSession(saved);
    setNotice(null);
    return true;
  };
  const signedOut = (token: Session["token"]) => {
    if (token !== session()?.token || adopt()) return;
    setSession(null);
    setNotice("This browser was signed out.");
  };
  const stored = (event: StorageEvent) => {
    if (event.key === SESSION) adopt();
  };
  window.addEventListener("storage", stored);
  onCleanup(() => window.removeEventListener("storage", stored));
  return (
    <Switch>
      <Match when={grant()}>
        {(grant) => (
          <Pair
            grant={grant()}
            onPaired={(paired) => {
              setGrant(null);
              setSession(paired);
            }}
            onRefused={(why) => {
              setGrant(null);
              setNotice(why);
            }}
          />
        )}
      </Match>
      <Match when={session()} keyed>
        {(current) => <Dashboard session={current} onSignedOut={signedOut} />}
      </Match>
      <Match when={true}>
        <Unpaired notice={notice()} />
      </Match>
    </Switch>
  );
}

function Unpaired(props: { notice: string | null }) {
  return (
    <main class="welcome">
      <div class="pair">
        <h1>This browser isn't paired</h1>
        <Show when={props.notice}>
          {(notice) => (
            <p class="notice" role="alert">
              {notice()}
            </p>
          )}
        </Show>
        <p>
          In Mira on your Mac, open Settings → Remote access, press Pair… and open the link it
          shows.
        </p>
      </div>
    </main>
  );
}

function Pair(props: {
  grant: string;
  onPaired: (session: Session) => void;
  onRefused: (why: string) => void;
}) {
  const [failed, setFailed] = createSignal(false);
  const connect = async () => {
    const result = await pair(props.grant);
    switch (result.kind) {
      case "paired":
        return props.onPaired(result.session);
      case "expired":
        return props.onRefused("That link expired. Pair again on your Mac.");
      case "refused":
        return props.onRefused("That link was already used or replaced by a newer one.");
      case "failed":
        return setFailed(true);
    }
  };
  return (
    <main class="welcome">
      <div class="pair">
        <h1>Pair this browser</h1>
        <Show when={failed()}>
          <p class="notice" role="alert">
            Mira didn't answer. Check that it's open on your Mac.
          </p>
        </Show>
        <Button class="btn" data-variant="primary" onClick={connect}>
          Connect
        </Button>
      </div>
    </main>
  );
}
