using System.ComponentModel;
using System.Net;
using Skua.Core.Interfaces;
using Skua.Core.Interfaces.Services;
using Skua.Core.Models.Auras;
using Skua.Core.Models.Skills;

namespace Mira.Skua.Bot;

public static class Unsupported
{
    public static NotSupportedException Member(string member) => new($"Mira doesn't support Bot.{member} yet.");
}

sealed class UnsupportedAuto : IScriptAuto
{
    public event PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public bool IsRunning => throw Unsupported.Member("Auto.IsRunning");

    public void StartAutoAttack(string? className = null, ClassUseMode classUseMode = ClassUseMode.Base, int[]? manualMapIDs = null) =>
        throw Unsupported.Member("Auto.StartAutoAttack");

    public void StartAutoHunt(string? className = null, ClassUseMode classUseMode = ClassUseMode.Base, int[]? manualMapIDs = null) =>
        throw Unsupported.Member("Auto.StartAutoHunt");

    public void Stop() => throw Unsupported.Member("Auto.Stop");

    public ValueTask StopAsync() => throw Unsupported.Member("Auto.StopAsync");
}

sealed class UnsupportedStats : IScriptBotStats
{
    public event PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public int Deaths { get => throw Unsupported.Member("Stats.Deaths"); set => throw Unsupported.Member("Stats.Deaths"); }

    public int Drops { get => throw Unsupported.Member("Stats.Drops"); set => throw Unsupported.Member("Stats.Drops"); }

    public int Kills { get => throw Unsupported.Member("Stats.Kills"); set => throw Unsupported.Member("Stats.Kills"); }

    public int QuestsAccepted { get => throw Unsupported.Member("Stats.QuestsAccepted"); set => throw Unsupported.Member("Stats.QuestsAccepted"); }

    public int QuestsCompleted { get => throw Unsupported.Member("Stats.QuestsCompleted"); set => throw Unsupported.Member("Stats.QuestsCompleted"); }

    public int Relogins { get => throw Unsupported.Member("Stats.Relogins"); set => throw Unsupported.Member("Stats.Relogins"); }

    public int InventorySpace => throw Unsupported.Member("Stats.InventorySpace");

    public int InventoryFilledSpace => throw Unsupported.Member("Stats.InventoryFilledSpace");

    public int InventoryFreeSpace => throw Unsupported.Member("Stats.InventoryFreeSpace");

    public int BankSpace => throw Unsupported.Member("Stats.BankSpace");

    public int BankFilledSpace => throw Unsupported.Member("Stats.BankFilledSpace");

    public int BankFreeSpace => throw Unsupported.Member("Stats.BankFreeSpace");

    public void Reset() => throw Unsupported.Member("Stats.Reset");

    public void GetSpace() => throw Unsupported.Member("Stats.GetSpace");
}

sealed class UnsupportedAuraMonitor : IAuraMonitorService
{
    public bool IsMonitoring => throw Unsupported.Member("AuraMonitor.IsMonitoring");

    public int SubscriberCount => throw Unsupported.Member("AuraMonitor.SubscriberCount");

    public event Action<string, DateTimeOffset, float, float, SubjectType>? AuraActivated
    {
        add => throw Unsupported.Member("AuraMonitor.AuraActivated");
        remove => throw Unsupported.Member("AuraMonitor.AuraActivated");
    }

    public event Action<string, SubjectType>? AuraDeactivated
    {
        add => throw Unsupported.Member("AuraMonitor.AuraDeactivated");
        remove => throw Unsupported.Member("AuraMonitor.AuraDeactivated");
    }

    public event Action<string, float, float, SubjectType>? AuraStackChanged
    {
        add => throw Unsupported.Member("AuraMonitor.AuraStackChanged");
        remove => throw Unsupported.Member("AuraMonitor.AuraStackChanged");
    }

    public void EnsureMonitoring(int pollIntervalMs = 100) => throw Unsupported.Member("AuraMonitor.EnsureMonitoring");

    public void StartMonitoring(int pollIntervalMs = 100) => throw Unsupported.Member("AuraMonitor.StartMonitoring");

    public void StopMonitoring() => throw Unsupported.Member("AuraMonitor.StopMonitoring");

    public void Dispose() => throw Unsupported.Member("AuraMonitor.Dispose");
}

sealed class UnsupportedGameProxy : ICaptureProxy
{
    public event PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public IPEndPoint? Destination
    {
        get => throw Unsupported.Member("GameProxy.Destination");
        set => throw Unsupported.Member("GameProxy.Destination");
    }

    public List<IInterceptor> Interceptors => throw Unsupported.Member("GameProxy.Interceptors");

    public bool Running => throw Unsupported.Member("GameProxy.Running");

    public void Start() => throw Unsupported.Member("GameProxy.Start");

    public void Stop() => throw Unsupported.Member("GameProxy.Stop");
}
