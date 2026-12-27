---
title: Getting started
order: 1
---

Mira runs AdventureQuest Worlds on Apple silicon Macs with macOS 26 or later.

## Install

1. Download `Mira.dmg` from the [latest release](https://github.com/toommyliu/mira/releases/latest).
2. Drag Mira to **Applications** and open it. Because Mira isn't notarized, macOS will block the first launch.
3. In **System Settings** → **Privacy & Security**, click **Open Anyway**.

After that, Mira updates itself automatically. Scripts, armies, and other data live in `~/Mira`.

## Windows

Each account runs in its own tab, and tool windows follow whichever tab is selected.

| Window              | What it does                                                                 |
| ------------------- | ---------------------------------------------------------------------------- |
| **Scripts**         | [Run scripts](/docs/scripting/writing-scripts/basics/) and install packages. |
| **Manager**         | Save accounts and launch setups.                                             |
| **Combat profiles** | Edit [skill rotations](/docs/app/combat-profiles/).                          |
| **Environment**     | Manage automatic drops, quest turn-ins, and boosts.                          |
| **Packets**         | Inspect and send game packets.                                               |
| **Loader/grabber**  | Load shops and quests, and inspect game data.                                |

## Mira Lite

Lite runs scripts without showing the game. You can use Lite and regular Mira in the same window.

To switch modes, click the eye button at the right end of the game bar after signing in. Mira remembers your choice for that character. You can also open a saved account’s menu in **Manager** and select **Launch in Lite**.

![A Lite tab showing the character, server, map, and cell, with the eye button next to Jump.](/mira-lite.png)

Switching reconnects the tab, so you may lose temporary items. Your queue, inputs, and logs stay in the tab. If **Restart after reconnecting** is on, the running script starts over. Otherwise the script stops and the queue pauses.

Switch back to regular Mira to play by hand, sell items, or run a script that needs a feature Lite doesn’t support.
