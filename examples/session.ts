import { Session } from "mira";

const WATCH = "";

export default function* () {
  for (const tab of yield* Session.getAll()) {
    const where = tab.place
      ? `${tab.place.map}-${tab.place.room ?? "?"} ${tab.place.cell} on ${tab.place.server}`
      : "offline";
    const script = tab.script ? `, running ${tab.script}` : "";
    console.log(`${tab.username}${tab.self ? " (this tab)" : ""}: ${where}${script}`);
  }

  if (WATCH) {
    const statuses = yield* Session.subscribe(WATCH);
    for (let changes = 0; changes < 5; changes++) {
      const status = yield* statuses.take();
      console.log(
        `${WATCH}: ${status?.place ? `${status.place.map} ${status.place.cell}` : "no place"}`,
      );
    }
  }
}
