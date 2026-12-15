---
title: Setup
order: 10
---

Mira includes C# support and its own .NET runtime. If you already use Mira, update the app to get both. You can [run your own scripts](/docs/scripting/skua/run/#run-skua-scripts-from-your-own-folders) right away.

[Skua](https://github.com/auqw/Skua) support is experimental. An [unsupported call](/docs/scripting/skua/unsupported/) stops the script. Loading options and running scripts both execute C# with your Mac account's permissions. Choose sources you trust.

## Install the Skua package

Install this optional collection for community scripts and shared helpers such as `CoreBots.cs`.

1. In **Scripts**, select **Install package**.
2. Under **Recommended**, select **Install** next to **Skua**.

Mira installs the [Skua branch of auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua) in `~/Mira/skua/Scripts`. Search by script name, description, or tag.

## Update or remove scripts

Mira updates C# support with the app. The collection follows the usual [package update process](/docs/scripting/packages/#update-a-package). Stop active C# scripts before updating or removing the collection.

Uninstalling the package moves its scripts and local edits to the Trash. You can still run scripts from your own folders.

## Next steps

- [Set CoreBots options](/docs/scripting/skua/core-bots/).
- [Run a Skua script](/docs/scripting/skua/run/).
