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
  const connect = async (grant: string) => {
    const result = await pair(grant);
    switch (result.kind) {
      case "paired":
        setGrant(null);
        setSession(result.session);
        return;
      case "expired":
        setGrant(null);
        setNotice("That link expired. Pair again on your Mac.");
        return;
      case "refused":
        setGrant(null);
        setNotice("That link was already used or replaced by a newer one.");
        return;
      case "failed":
        setNotice("Mira didn't answer. Check that it's open on your Mac.");
    }
  };
  const stored = (event: StorageEvent) => {
    if (event.key === SESSION) adopt();
  };
  window.addEventListener("storage", stored);
  onCleanup(() => window.removeEventListener("storage", stored));
  return (
    <Switch>
      <Match when={grant()}>
        {(grant) => <Pair notice={notice()} onConnect={() => connect(grant())} />}
      </Match>
      <Match when={session()} keyed>
        {(current) => <Dashboard session={current} onSignedOut={signedOut} />}
      </Match>
      <Match when={true}>
        <Unpaired notice={notice()} onLink={connect} />
      </Match>
    </Switch>
  );
}

const PAIRING_LINK = /^https?:\/\/[^/\s]+\/pair#\S+$/;

function PasteLink(props: { onLink: (link: string) => void }) {
  return (
    <>
      <p>
        In Mira on your Mac, open Settings → Remote access, press Pair and copy the link, then paste
        it here.
      </p>
      <input
        class="input"
        aria-label="Pairing link"
        autofocus
        placeholder="https://my-mac.example.ts.net/pair#…"
        onInput={(event) => {
          const link = event.currentTarget.value.trim();
          if (!PAIRING_LINK.test(link)) return;
          event.currentTarget.select();
          props.onLink(link);
        }}
      />
    </>
  );
}

function Unpaired(props: { notice: string | null; onLink: (link: string) => void }) {
  const steps = import.meta.env.DEV ? (
    <PasteLink onLink={props.onLink} />
  ) : (
    <p>
      In Mira on your Mac, open Settings → Remote access, press Pair
      {location.hostname === "127.0.0.1"
        ? " and open the link for this Mac."
        : ", choose On another device, and open the link it shows."}
    </p>
  );
  return (
    <main class="welcome">
      <div class="pair">
        <h1>This browser isn't paired</h1>
        <Notice text={props.notice} />
        {steps}
      </div>
    </main>
  );
}

function Pair(props: { notice: string | null; onConnect: () => void }) {
  return (
    <main class="welcome">
      <div class="pair">
        <h1>Pair this browser</h1>
        <Notice text={props.notice} />
        <Button class="btn" data-variant="primary" onClick={() => props.onConnect()}>
          Connect
        </Button>
      </div>
    </main>
  );
}

function Notice(props: { text: string | null }) {
  return (
    <Show when={props.text}>
      {(text) => (
        <p class="notice" role="alert">
          {text()}
        </p>
      )}
    </Show>
  );
}
