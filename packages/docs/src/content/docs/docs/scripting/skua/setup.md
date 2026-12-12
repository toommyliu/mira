---
title: Setup
order: 10
---

Mira has experimental support for Skua's C# scripts. A script that uses a [call Mira doesn't support yet](/docs/scripting/skua/unsupported/) stops with an error that names the call.

Mira’s Skua support builds on the work of the authors and maintainers of [Skua](https://github.com/auqw/Skua) and [auqw/Scripts](https://github.com/auqw/Scripts).

## Install .NET 10 or later

Skua scripts need the .NET 10 runtime or later. Download it from [dot.net](https://dot.net).

Mira looks for `dotnet` on your `PATH`, then asks your login shell. A `dotnet` that your shell profile sets up works too.

## Install the Skua package

The Skua package is the `Skua` branch of [auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua), the script repository that Skua uses.

1. Open **Scripts** and select **Install package**.
2. Under **Recommended**, select **Install** beside **Skua**.

Mira saves the package in `~/Mira/skua/Scripts` and lists it as **Skua** under **Packages**. It shows each script that the repository's `scripts.json` names, with the script's name, description, and tags. Search in **Scripts** matches all three.

The Skua package updates like [any other package](/docs/scripting/packages/#update-a-package).

## Next steps

- [Run a Skua script](/docs/scripting/skua/run/) from the package or from your own folders.
- Set the [CoreBots options](/docs/scripting/skua/core-bots/) that most Skua scripts read.
