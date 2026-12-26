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
2. Under **Recommended**, click **Install** beside **UltrasLW**.

Mira installs it into `~/Mira/skua/UltrasLW` and updates it separately from Skua. If you uninstall Skua, the UltrasLW scripts stay hidden until you install Skua again.

## Write your own scripts

Save scripts in `~/Mira/scripts`, or add another folder in **Scripts**. Mira lists any `.cs` file that contains `ScriptMain(`.

Add a `//cs_include` line for each Skua file you use:

```csharp
//cs_include Scripts/CoreBots.cs
//cs_include Scripts/CoreAdvanced.cs
//cs_include Scripts/Nation/CoreNation.cs
//cs_include UltrasLW/CoreLoneWolf.cs
//cs_include /Users/you/Mira/scripts/MyHelpers.cs

public class FarmEssences
{
    private CoreBots Core => CoreBots.Instance;
    private CoreAdvanced Adv = new();
    private CoreNation Nation = new();
    private CoreLoneWolf LoneWolf = new();

    public void ScriptMain(IScriptInterface bot)
    {
        Core.SetOptions();
        LoneWolf.SetAntiLag();

        Adv.GearStore();
        Nation.EssenceofNulgath(20);
        Adv.GearStore(true);

        Core.SetOptions(false);
    }
}
```

`Scripts/` and `UltrasLW/` are folders in `~/Mira/skua`. If your script is inside another folder with its own `CoreBots.cs`, Mira looks for both in that folder instead. You can also use an absolute path to any file.
