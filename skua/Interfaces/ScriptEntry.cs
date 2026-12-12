using Skua.Core.Interfaces.Services;
using Skua.Core.Models;

namespace Skua.Core.Interfaces;

public interface IScriptInterface
{
    static IScriptInterface Instance { get; protected set; }

    IScriptStatus Manager { get; }
    IScriptOptionContainer? Config { get; }
    IScriptOption Options { get; }
    IScriptEvent Events { get; }
    IScriptHandlers Handlers { get; }
    bool ShouldExit { get; }
    Random Random { get; set; }
    Version Version { get; }

    void Log(string message);
    bool? ShowMessageBox(string message, string caption, bool yesAndNo = false);
    DialogResult ShowMessageBox(string message, string caption, params string[] buttons);

    Task Schedule(int delay, Action<IScriptInterface> action);
    Task Schedule(int delay, Func<IScriptInterface, Task> function);
    void Sleep(int ms);
    Task SleepAsync(int ms);
    Task StopAsync(bool runScriptStoppingEvent = true);

    [Obsolete("Use StopAsync instead for proper async/await pattern.")]
    void Stop(bool runScriptStoppingEvent = true);

    IScriptAccounts Accounts { get; }
    IScriptServers Servers { get; }
    IScriptSend Send { get; }
    IFlashUtil Flash { get; }
    ICaptureProxy GameProxy { get; }

    IScriptPlayer Player { get; }
    IScriptMap Map { get; }
    IScriptMonster Monsters { get; }
    IScriptQuest Quests { get; }
    IScriptFaction Reputation { get; }
    IScriptLite Lite { get; }
    IScriptWait Wait { get; }

    IScriptInventory Inventory { get; }
    IScriptTempInv TempInv { get; }
    IScriptHouseInv House { get; }
    IScriptBank Bank { get; }
    IScriptInventoryHelper InvHelper { get; }
    IScriptShop Shops { get; }
    IScriptDrop Drops { get; }
    IScriptBoost Boosts { get; }
    void SellJunk();

    IScriptCombat Combat { get; }
    IScriptSkill Skills { get; }
    IScriptSelfAuras Self { get; }
    IScriptTargetAuras Target { get; }
    IAuraMonitorService AuraMonitor { get; }
    IUltraBossHelper UltraBossHelper { get; }
    IScriptHunt Hunt { get; }
    IScriptKill Kill { get; }
    IScriptAuto Auto { get; }
    IScriptBotStats Stats { get; }
}
