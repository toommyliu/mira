import { Quests } from "mira";

// Mira 0.4 exposes load and only reads cached quests. Newer runtimes hide the compatibility method.
const needsLoad = Object.prototype.propertyIsEnumerable.call(Quests, "load");

export function* dailyQuest(id: number) {
  if (needsLoad) yield* Quests.loadBatch([id], { silent: true });
  const quest = yield* Quests.get(id);
  if (quest === null) throw new Error(`Quest ${id} didn't load.`);
  const canRun =
    "status" in quest
      ? quest.status === "available" || quest.status === "inProgress"
      : (yield* Quests.isAvailable(id)) || (yield* Quests.isInProgress(id));
  return { quest, canRun };
}
