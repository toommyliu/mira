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
- `Bot.Shops.LoadHairShop`
- `Bot.UltraBossHelper.IsCounterAttackActive`, `AnalyzeChargeMechanics`, `CheckAuraThreshold`, `GetAurasMatchingPattern`, and `ShouldUseSkill`

A Skua script also can't start or restart a script. Start and restart Skua scripts from **Scripts**.
