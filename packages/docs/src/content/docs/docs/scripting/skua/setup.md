---
title: Setup
order: 10
---

Mira sets up .NET automatically when you install the Skua package, load C# options or [run your own script](/docs/scripting/skua/run/#run-skua-scripts-from-your-own-folders). The first setup needs an internet connection to download about 32 MiB from GitHub. You can leave any .NET installation on your Mac as it is.

[Skua](https://github.com/auqw/Skua) support is experimental. An [unsupported call](/docs/scripting/skua/unsupported/) stops the script. Loading options and running scripts both execute C# with your Mac account's permissions. Choose sources you trust.

## Install the Skua package

Install this optional collection for community scripts and shared helpers such as `CoreBots.cs`.

1. In **Scripts**, select **Install package**.
2. Under **Recommended**, select **Install** next to **Skua**.

Mira installs the [Skua branch of auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua) in `~/Mira/skua/Scripts`. Search by script name, description, or tag.

## Update or remove scripts

Mira reuses its private runtime across app updates. When a new version of Mira needs a different runtime, it downloads it automatically. If GitHub is unavailable during setup, retry the install or script when you’re back online.

The collection follows the usual [package update process](/docs/scripting/packages/#update-a-package). Stop active C# scripts before updating or removing the collection.

Uninstalling the package moves its scripts and local edits to the Trash. Mira keeps the runtime so you can still run scripts from your own folders.

## Next steps

- [Set CoreBots options](/docs/scripting/skua/core-bots/).
- [Run a Skua script](/docs/scripting/skua/run/).
