---
title: Unsupported calls
order: 13
---

An unsupported Skua call stops the script. The error names the call.

- `Bot.Auto`, `Bot.Stats`, `Bot.AuraMonitor`, and `Bot.GameProxy`
- `Bot.SellJunk`
- `Bot.Flash.FromFlashXml`
- `Bot.Manager.Compile` and `Bot.Manager.LoadScriptConfig`
- `Bot.Map.FindMapItems` and `Bot.Map.ClearMapItemsCache`
- `Bot.Quests.LoadCachedQuests` and `Bot.Quests.GetCachedQuests`
- `Bot.Servers.ConnectIP` and `Bot.Servers.ReloginIP`
- `Bot.UltraBossHelper.IsCounterAttackActive`, `AnalyzeChargeMechanics`, `CheckAuraThreshold`, `GetAurasMatchingPattern`, and `ShouldUseSkill`

Skua scripts can't restart themselves or launch other scripts. Start or restart them from **Scripts**.

## Custom C# scripts

Mira supports the string, collection, and reflection extensions in `Skua.Core.Utils`. The following Skua APIs are unavailable when Mira compiles a custom script.

- Script downloads and updates through `IGetScriptsService`. [Install the Skua package](/docs/scripting/skua/setup/#install-the-skua-package) to let Mira manage updates.
- Networking and browser helpers, including `HttpClients`, `NetworkUtils`, `ValidatedHttpExtensions`, `Skua.Core.Utils.WebClient`, and `Link.OpenBrowser`.
- `RangedObservableCollection<T>`, `SynchronizedList<T>`, and `TimeLimiter`.
- `IDecamelizer`, `Decamelizer` and its options, `DefaultProvider`, `ITypedValueProvider`, `DefaultTypedValueProvider`, and `UnixDateTimeConverter`.

### Desktop client types

Mira supports `Skua.Core.Models.GitHub.ScriptInfo` for reading script metadata and checking local files. Custom scripts that reference any of the following desktop types won't compile.

- Client files and updates — `IClientFilesService`, `IClientUpdateService`, `UpdateInfo`, and `Asset`.
- GitHub sign-in and repository data — `DeviceCodeResponse`, `TokenResponse`, `GitHubCommit`, `CommitDetails`, `CommitAuthor`, `GitHubCompare`, `GitHubFile`, `GoalObject`, `ScriptRepo`, `ScriptTree`, and `ScriptTreeInfo`.
- Settings and accounts — `ISettingsService`, `AppRole`, `SettingsRoot`, `SharedSettings`, `ClientSettings`, `ManagerSettings`, `AccountData`, `GroupData`, `AccountDataDictionaryJsonConverter`, and `StringCollectionJsonConverter`.
- Windows and input — `IWindowService`, `IManagedWindow`, `IDispatcherService`, `IClipboardService`, `IHotKeyService`, `IHotKey`, and `HotKey`.
- Themes and sound — `IThemeService`, `ColorScheme`, `ThemeChangedEventHandler`, `SchemeChangedEventHandler`, and `ISoundService`.
- Desktop tools — `IProcessService`, `IGrabberService`, `GrabberTypes`, `IJunkService`, and `IMapService`.
