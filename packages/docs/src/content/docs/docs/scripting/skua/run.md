---
title: Running scripts
order: 11
---

Run Skua scripts from the Skua package or from your own folders. Both need [.NET 10 or later](/docs/scripting/skua/setup/#install-net-10-or-later).

## Run a Skua script

Select the script in **Scripts**, then click **Run** or **Add to queue**.

To edit [script inputs](/docs/scripting/inputs/), choose **Load options** in the inspector or in the menu beside **Start**. Loading options runs C# code with your permissions. Only load options or run scripts from sources you trust.

You can browse and queue scripts without loading options. When you run a script, Mira uses its saved values and defaults. Each queue entry keeps its own values. A compile that runs longer than two minutes stops.

If the script, an included file, or the folder Mira uses for `CoreBots.cs` changes, choose **Load options** again to edit the inputs. Mira restores unfinished edits when the options still match. If Mira couldn't read the options, use the same button to retry.

Mira shows a script's message boxes as dialogs. When a run ends, Mira undoes the changes the run made to drops, quests, boosts, and game settings.

## Run Skua scripts from your own folders

Mira lists `.cs` files that contain `ScriptMain(` in `~/Mira/scripts` and in each folder you add in **Scripts**. They appear under their file names.

To compile a script, Mira looks for the nearest folder above it that has a `CoreBots.cs`. A script in your own clone of auqw/Scripts uses that clone. A script outside any such folder compiles against the Skua package, so `//cs_include Scripts/CoreBots.cs` resolves to the installed copy. Install the [Skua package](/docs/scripting/skua/setup/#install-the-skua-package) before you run that kind of script.
