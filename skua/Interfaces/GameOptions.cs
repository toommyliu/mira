using System.Collections.Immutable;
using System.ComponentModel;
using Skua.Core.Models;

namespace Skua.Core.Interfaces;

public interface IScriptOption : INotifyPropertyChanged
{
    ImmutableDictionary<string, Func<object>> OptionDictionary { get; }
    void Save();
    void Reset();
    void ResetToDefault();

    int ActionDelay { get; set; }
    int LoadTimeout { get; set; }
    int MaximumTries { get; set; }
    int QuestAcceptAndCompleteTries { get; set; }
    bool SafeTimings { get; set; }

    bool AutoRelogin { get; set; }
    bool AutoReloginAny { get; set; }
    bool SafeRelogin { get; set; }
    bool RetryRelogin { get; set; }
    string? ReloginServer { get; set; }
    int ReloginTries { get; set; }
    int ReloginTryDelay { get; set; }
    int LoginTimeout { get; set; }

    bool PrivateRooms { get; set; }
    int PrivateNumber { get; set; }
    int JoinMapTries { get; set; }
    int WalkSpeed { get; set; }
    bool DisableCollisions { get; set; }
    bool SkipCutscenes { get; set; }

    HuntPriorities HuntPriority { get; set; }
    int HuntBuffer { get; set; }
    int HuntDelay { get; set; }
    bool AggroMonsters { get; set; }
    bool AggroAllMonsters { get; set; }
    bool AttackWithoutTarget { get; set; }
    bool Magnetise { get; set; }
    bool InfiniteRange { get; set; }
    bool RestPackets { get; set; }
    bool AcceptACDrops { get; set; }
    bool AcceptAllDrops { get; set; }
    bool RejectAllDrops { get; set; }

    string CustomName { get; set; }
    int NameColor { get; set; }
    string CustomGuild { get; set; }
    int GuildColor { get; set; }
    bool HidePlayers { get; set; }
    bool DisableDeathAds { get; set; }
    bool DisableFX { get; set; }
    bool LagKiller { get; set; }
    bool ShowFPS { get; set; }
    int SetFPS { get; set; }
}
