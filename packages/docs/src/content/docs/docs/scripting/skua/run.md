---
title: Running scripts
order: 11
---

Mira can run C# scripts from your own folders or the [Skua package](/docs/scripting/skua/setup/#install-the-skua-package).

## Run a Skua script

In **Scripts**, select a script and click **Run** or **Add to queue**. Mira uses saved values and defaults unless you change them. Each queue entry keeps its own values.

Selecting a package script loads its [inputs](/docs/scripting/inputs/) automatically and can run C#. For local or edited scripts, choose **Load options** in the inspector or beside **Start**.

Mira restores unfinished edits when the options and saved values still match. Compilation times out after 2 minutes.

When the run ends, Mira restores your drop, quest, boost, and game settings.

## Run Skua scripts from your own folders

Save `.cs` files in `~/Mira/scripts` or add their folder in **Scripts**. Each file must contain `ScriptMain(`.

Mira resolves relative includes from the nearest folder containing `CoreBots.cs`, starting in the script's folder and checking each parent. If it finds no copy, it uses `~/Mira/skua/Scripts`. [Install the Skua package](/docs/scripting/skua/setup/#install-the-skua-package) to get the standard helpers there.
