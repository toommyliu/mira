---
title: Unsupported calls
order: 13
---

Calling any of these Skua APIs stops the script with an error naming the call.

- `Bot.Auto`, `Bot.Stats`, `Bot.AuraMonitor`, and `Bot.GameProxy`
- `Bot.SellJunk`
- Setting `Bot.Combat.EnableCounterHandler` to `true`
- Subscribing to `Bot.Events.CounterAttack` or `Bot.Events.ReloginTriggered`
- `Bot.Flash.FromFlashXml`
- `Bot.Manager.Compile` and `Bot.Manager.LoadScriptConfig`
- `Bot.Map.FindMapItems` and `Bot.Map.ClearMapItemsCache`
- `Bot.Quests.LoadCachedQuests` and `Bot.Quests.GetCachedQuests`
- `Bot.Servers.ConnectIP` and `Bot.Servers.ReloginIP`
- `Bot.UltraBossHelper.IsCounterAttackActive`, `AnalyzeChargeMechanics`, `CheckAuraThreshold`, `GetAurasMatchingPattern`, and `ShouldUseSkill`
