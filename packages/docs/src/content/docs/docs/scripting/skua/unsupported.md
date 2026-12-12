---
title: Unsupported calls
order: 13
---

These calls stop the run with `Mira doesn't support Bot.<name> yet.`:

- `Bot.Auto`, `Bot.Stats`, `Bot.AuraMonitor`, and `Bot.GameProxy`
- `Bot.SellJunk`
- `Bot.Flash.FromFlashXml`
- `Bot.Manager.Compile` and `Bot.Manager.LoadScriptConfig`
- `Bot.Map.FindMapItems` and `Bot.Map.ClearMapItemsCache`
- `Bot.Quests.LoadCachedQuests` and `Bot.Quests.GetCachedQuests`
- `Bot.Servers.ConnectIP` and `Bot.Servers.ReloginIP`
- `Bot.UltraBossHelper.IsCounterAttackActive`, `AnalyzeChargeMechanics`, `CheckAuraThreshold`, `GetAurasMatchingPattern`, and `ShouldUseSkill`

A Skua script also can't start or restart a script. Start and restart Skua scripts from **Scripts**.

## Custom C# scripts

Mira supports the string, collection, and reflection extensions in `Skua.Core.Utils`. The following Skua APIs are unavailable when Mira compiles a custom script.

- Script downloads and updates through `IGetScriptsService`. [Install the Skua package](/docs/scripting/skua/setup/#install-the-skua-package) to let Mira manage updates.
- Networking and browser helpers, including `HttpClients`, `NetworkUtils`, `ValidatedHttpExtensions`, `Skua.Core.Utils.WebClient`, and `Link.OpenBrowser`.
- `RangedObservableCollection<T>`, `SynchronizedList<T>`, and `TimeLimiter`.
- `IDecamelizer`, `Decamelizer` and its options, `DefaultProvider`, `ITypedValueProvider`, `DefaultTypedValueProvider`, and `UnixDateTimeConverter`.
