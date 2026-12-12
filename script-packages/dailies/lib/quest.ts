import { Quests } from "mira";

export function* dailyQuest(id: number) {
  // Mira 0.4.0 only reads cached quests and returns them without a status.
  if ("load" in Quests) yield* Quests.loadBatch([id], { silent: true });
  const quest = yield* Quests.get(id);
  if (quest === null) throw new Error(`Quest ${id} didn't load.`);
  const canRun =
    "status" in quest
      ? quest.status === "available" || quest.status === "inProgress"
      : (yield* Quests.isAvailable(id)) || (yield* Quests.isInProgress(id));
  return { quest, canRun };
}
