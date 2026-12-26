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

## Install UltrasLW

[UltrasLW](https://github.com/l0newolf12/UltrasLW) is a separate collection of army scripts for ultra bosses and dungeons. Its scripts use CoreBots from the Skua package, so install Skua first.

1. In **Scripts**, click **Install package**.
2. Under **Recommended**, click **Install** beside **UltrasLW**, or paste `github.com/l0newolf12/UltrasLW` into **GitHub link**.

Mira installs it into `~/Mira/skua/UltrasLW` and updates it separately from Skua. If you uninstall Skua, the UltrasLW scripts stay hidden until you install Skua again.

## Run your own scripts

Save `.cs` files containing `ScriptMain(` in `~/Mira/scripts` or add their folder in **Scripts**. Relative includes resolve from the nearest parent folder containing `CoreBots.cs`, falling back to `~/Mira/skua/Scripts`.

Scripts that use `~/Mira/skua/Scripts` can include UltrasLW files with paths like `Scripts/UltrasLW/CoreLoneWolf.cs`. These paths use the installed package before a copy in `~/Mira/skua/Scripts/UltrasLW`. A script that you run from the copy uses the files beside it.
