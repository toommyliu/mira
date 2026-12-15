---
title: Combat profiles
order: 3
---

A combat profile sets the skill order for **Auto attack** and scripts.

## Create a profile

1. Open **Auto attack** on the game bar and select **Edit profiles…**.
2. Open the profile menu in the title bar and select **New profile**.
3. Name the profile, choose skills, and select **Save**.

Use the profile menu to switch profiles. **Revert** undoes unsaved changes. **Discard** removes a new, unsaved profile.

## Use a profile in a script

[`Combat.kill`](/reference/combat/#kill) and [`Combat.farm`](/reference/combat/#farm) accept a saved name like `{ profile: "Generic" }`. Saved changes apply mid-fight.

To keep a rotation in the script, pass a [`Profile`](/reference/combat/#Profile) directly.

```ts
import { Combat, type Profile } from "mira";

const boss: Profile = {
  onCooldown: "skip",
  triggers: [{ includes: "prepares", skill: 3 }],
  priority: [{ skill: 5, when: [{ type: "hp", of: "me", atMost: "30%" }] }],
  steps: [{ skill: 1 }, { skill: 4, onCooldown: "wait", pauseAfter: "500 millis" }],
};

export default function* () {
  yield* Combat.kill("*", { profile: boss });
}
```

## Choose skills

1. **Triggers** respond to combat or server messages, even during `pauseAfter`. A match allows one cast within 3 seconds. A new match resets the timer.
2. **Priority** picks the first ready skill whose conditions match.
3. **Steps** repeat in order. On cooldown, `"skip"` advances and `"wait"` holds the current step.

A step can override the profile's `onCooldown`. In the example, skill 4 waits for its cooldown, then pauses priority and rotation skills for 500 ms.

## Add conditions

Every condition in `when` must pass. Choose `atMost` or `atLeast` for each bound.

| Type   | Target                           | Bound                         |
| ------ | -------------------------------- | ----------------------------- |
| `hp`   | `me` or `anyAlly`                | Points or a percentage        |
| `mp`   | Your character                   | Points or a percentage        |
| `aura` | A named aura on `me` or `target` | `stacks` (default) or `value` |

For HP and MP, use whole points from 0 to 4,294,967,295 or a whole percentage from `"0%"` to `"100%"`. For example, `atMost: 500` checks for 500 points or less, and `atMost: "30%"` checks for 30% of the maximum or less.

A missing aura counts as zero.
