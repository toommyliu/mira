---
title: Running scripts
order: 11
---

Run Skua scripts from the package or your own folders. Both require [.NET 10 or later](/docs/scripting/skua/setup/#install-net-10-or-later).

## Run a Skua script

In **Scripts**, select a script, review its [inputs](/docs/scripting/inputs/), then click **Run** or **Add to queue**.

If Mira can't read the options, the script uses its defaults. Compilation times out after 2 minutes.

When the run ends, Mira restores your drop, quest, boost, and game settings.

## Run Skua scripts from your own folders

Save `.cs` files in `~/Mira/scripts` or add their folder in **Scripts**. Each file must contain `ScriptMain(`.

Mira uses the nearest `CoreBots.cs` in the script's folder or a parent folder. If none exists, [install the Skua package](/docs/scripting/skua/setup/#install-the-skua-package) to supply it.
