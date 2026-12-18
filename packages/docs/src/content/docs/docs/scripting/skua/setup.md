---
title: Setup
order: 10
---

Support for [Skua](https://github.com/auqw/Skua) scripts is experimental. [Unsupported calls](/docs/scripting/skua/unsupported/) stop the script.

## Install the Skua package

1. In **Scripts**, select **Install package**.
2. Under **Recommended**, select **Install** beside **Skua**.

Mira installs the [Skua branch of auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua) in `~/Mira/skua/Scripts`. Search by script name, description, or tag, and configure [CoreBots options](/docs/scripting/skua/core-bots/) per account.

Skua follows the usual [package update process](/docs/scripting/packages/#update-a-package).

## Run your own scripts

Save `.cs` files in `~/Mira/scripts` or add their folder in **Scripts**. Each file must contain `ScriptMain(`.

Mira resolves relative includes from the nearest folder containing `CoreBots.cs`, starting in the script's folder and checking each parent. If it finds no copy, it uses `~/Mira/skua/Scripts`.

## Options and cleanup

Selecting a package script loads its [inputs](/docs/scripting/inputs/) automatically. For local or edited scripts, select **Load options** first. Compilation times out after 2 minutes.

When the run ends, Mira restores your drop, quest, boost, and game settings.
