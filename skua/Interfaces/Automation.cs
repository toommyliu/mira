using System.ComponentModel;
using Skua.Core.Models.Skills;

namespace Skua.Core.Interfaces;

public interface IScriptAuto : INotifyPropertyChanged
{
    bool IsRunning { get; }

    void StartAutoHunt(string? className = null, ClassUseMode classUseMode = ClassUseMode.Base, int[]? manualMapIDs = null);
    void StartAutoAttack(string? className = null, ClassUseMode classUseMode = ClassUseMode.Base, int[]? manualMapIDs = null);
    ValueTask StopAsync();
    void Stop();
}

public interface IScriptBotStats : INotifyPropertyChanged
{
    int Kills { get; set; }
    int Deaths { get; set; }
    int Relogins { get; set; }
    int QuestsAccepted { get; set; }
    int QuestsCompleted { get; set; }
    int Drops { get; set; }
    void Reset();

    int BankSpace { get; }
    int BankFreeSpace { get; }
    int BankFilledSpace { get; }
    int InventorySpace { get; }
    int InventoryFreeSpace { get; }
    int InventoryFilledSpace { get; }
    void GetSpace();
}
