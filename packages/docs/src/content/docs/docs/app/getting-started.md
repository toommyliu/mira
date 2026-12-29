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

Lite runs scripts without loading or drawing the game. The tab shows the character, connection status, and location. If the account has no login server, click **Choose server** in the tab.

Mira opens the regular game by default. In **Manager**, add or edit an account and turn on **Launch in Lite** to change how that account starts.

Click the eye button in the game bar to switch the current tab. Mira disconnects and signs back in on the same server. This leaves the saved launch setting unchanged. If a script was running, Mira restarts it when the same character comes back online.

Use regular Mira for manual play, the in-game bank window, and scripts that depend on Flash objects or the game's interface. Lite supports script access to bank items and ignores cosmetic Flash calls.
