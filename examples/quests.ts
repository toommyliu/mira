import { Flash, Player, Quests } from "mira";

const QUEST = 6552;
const BURST = [8152, 8153, 8154];

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and stand somewhere out of combat first.");
    return;
  }

  console.log(`accept ${BURST.join(", ")}: ${yield* Quests.acceptBatch(BURST)}`);

  const quest = yield* Quests.get(QUEST, { silent: false });
  if (!quest) {
    console.log(`Quest ${QUEST} didn't load.`);
    return;
  }

  console.log(
    `${quest.name} (${quest.id}) ${quest.status}, cadence ${quest.cadence}, once ${quest.once}`,
  );
  if (quest.slot !== null) {
    console.log(
      `  slot ${quest.slot} holds ${yield* Flash.call("world.getQuestValue", quest.slot)}, quest value ${quest.value}`,
    );
  }
  for (const need of quest.requirements) {
    console.log(`  needs ${need.name} x${need.quantity}`);
  }
  for (const reward of quest.rewards) {
    console.log(`  ${reward.kind} ${reward.name} x${reward.quantity} (${reward.dropChance}%)`);
  }

  if (quest.status === "available") {
    if (!(yield* Quests.accept(QUEST))) return;
  } else if (quest.status !== "inProgress") {
    return;
  }
  console.log(
    `accepted: ${(yield* Quests.getAccepted()).map((accepted) => accepted.id).join(", ")}`,
  );
  console.log(
    `can complete ${yield* Quests.canComplete(QUEST)}, max turn-ins ${yield* Quests.getMaxTurnIns(QUEST)}`,
  );

  const choice = quest.rewards.find((reward) => reward.kind === "choice");
  if (choice) {
    console.log(`complete without a pick: ${yield* Quests.complete(QUEST, { turnIns: 1 })}`);
    console.log(
      `complete picking ${choice.name}: ${yield* Quests.complete(QUEST, { rewardItemId: choice.itemId, turnIns: 1 })}`,
    );
  } else {
    console.log(`complete: ${yield* Quests.complete(QUEST, { turnIns: 1 })}`);
  }
  console.log(`in progress after: ${yield* Quests.isInProgress(QUEST)}`);
}
