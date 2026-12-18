---
title: Combat profiles
order: 3
---

A combat profile defines the skill rotation used by **Auto attack** and scripts.

## Create a profile

1. Open **Auto attack** on the game bar and select **Edit profiles…**.
2. Open the profile menu in the title bar and choose **New profile**.
3. Name the profile, add your skills, and save it.

## Skill order

Skills are evaluated in three tiers, from highest to lowest priority:

1. **Triggers** fire on matching combat or server messages, even during `pauseAfter`.
2. **Priority** casts the first ready skill whose conditions pass.
3. **Steps** loop in order, either skipping skills on cooldown (`"skip"`) or holding the step until ready (`"wait"`). Individual steps can override the profile's `onCooldown` setting.

## Conditions

Every condition in `when` must pass, using either `atMost` or `atLeast` for the threshold:

| Type   | Target                           | Bound                                         |
| ------ | -------------------------------- | --------------------------------------------- |
| `hp`   | `me` or `anyAlly`                | Whole points or percentage (`"0%"`–`"100%"`)  |
| `mp`   | Your character                   | Whole points or percentage (`"0%"`–`"100%"`)  |
| `aura` | A named aura on `me` or `target` | `stacks` (default) or `value`; missing is `0` |

## Use a profile in a script

Pass a saved profile's name to [`Combat.kill`](/reference/combat/#kill) or [`Combat.farm`](/reference/combat/#farm) (such as `{ profile: "Generic" }`); edits saved in the app apply mid-fight. You can also pass a [`Profile`](/reference/combat/#Profile) object inline:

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
