---
title: Setup
order: 10
---

Mira downloads .NET (about 32 MiB) the first time you use Skua and keeps it updated.

Only use scripts you trust. Even loading options runs C# with your Mac account's permissions.

## Install the Skua package

1. In **Scripts**, select **Install package**.
2. Under **Recommended**, select **Install** next to **Skua**.

Mira installs [community scripts](https://github.com/auqw/Scripts/tree/Skua) and [CoreBots](/docs/scripting/skua/core-bots/) in `~/Mira/skua/Scripts`. You can also [run your own scripts](/docs/scripting/skua/run/#run-skua-scripts-from-your-own-folders) without the package.

[Skua](https://github.com/auqw/Skua) support is experimental. [Unsupported calls](/docs/scripting/skua/unsupported/) stop the script.

## Update or remove scripts

Stop C# scripts before [updating](/docs/scripting/packages/#update-a-package) or uninstalling the package. Uninstalling moves scripts and local edits to the Trash but keeps .NET.
