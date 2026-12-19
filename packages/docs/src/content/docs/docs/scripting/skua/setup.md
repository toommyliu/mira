---
title: Getting started
order: 10
---

Mira has experimental support for running Skua scripts, though [unsupported calls](/docs/scripting/skua/unsupported/) will stop a script.

Mira's Skua support builds on the work of the authors and maintainers of [Skua](https://github.com/auqw/Skua) and [auqw/Scripts](https://github.com/auqw/Scripts).

## Install the Skua package

1. In **Scripts**, click **Install package**.
2. Under **Recommended**, click **Install** beside **Skua**.

This installs the [Skua branch of auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua) into `~/Mira/skua/Scripts`, where you can search by name, description, or tag, configure [CoreBots options](/docs/scripting/skua/core-bots/) per account, and update it like any other [package](/docs/scripting/packages/#install-a-package).

## Run your own scripts

Save `.cs` files containing `ScriptMain(` in `~/Mira/scripts` or add their folder in **Scripts**. Relative includes resolve from the nearest parent folder containing `CoreBots.cs`, falling back to `~/Mira/skua/Scripts`.

## Options and cleanup

Package scripts load their [inputs](/docs/scripting/inputs/) automatically when selected; for local or edited scripts, click **Load options** first. When a Skua script finishes, Mira restores your previous drop, quest, boost, and game settings.
