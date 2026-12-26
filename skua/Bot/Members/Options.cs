using System.Collections.Concurrent;
using System.Collections.Immutable;
using System.Reflection;
using System.Runtime.CompilerServices;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using Patch = Mira.Skua.Bot.Request.Patch;

namespace Mira.Skua.Bot.Members;

public sealed class Options(Game game, Paths paths, Func<Drops> drops) : IScriptOption
{
    private static readonly Dictionary<string, string> GamePaths = new()
    {
        [nameof(ShowFPS)] = "ui.mcFPS.visible",
        [nameof(NameColor)] = "world.myAvatar.pMC.pname.ti.textColor",
        [nameof(GuildColor)] = "world.myAvatar.pMC.pname.tg.textColor",
    };

    private static readonly Dictionary<string, object> Defaults = new()
    {
        [nameof(SafeTimings)] = true, [nameof(SetFPS)] = 30, [nameof(RetryRelogin)] = true, [nameof(ReloginServer)] = "Twilly",
        [nameof(CustomName)] = string.Empty, [nameof(NameColor)] = 0xFFFFFF, [nameof(CustomGuild)] = string.Empty,
        [nameof(WalkSpeed)] = 8, [nameof(LoadTimeout)] = 30000, [nameof(HuntDelay)] = 1000, [nameof(HuntBuffer)] = 1,
        [nameof(MaximumTries)] = 10, [nameof(ActionDelay)] = 800, [nameof(JoinMapTries)] = 3, [nameof(QuestAcceptAndCompleteTries)] = 30,
        [nameof(ReloginTries)] = 5, [nameof(ReloginTryDelay)] = 800, [nameof(LoginTimeout)] = 30000,
    };

    private readonly Dictionary<string, object?> values = [];
    private readonly ConcurrentDictionary<string, Patch> before = new();
    private readonly Lock renderingChange = new();
    private bool scriptSetMinimal;

    public event System.ComponentModel.PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public ImmutableDictionary<string, Func<object>> OptionDictionary => typeof(IScriptOption).GetProperties()
        .Where(property => property.CanWrite)
        .ToImmutableDictionary(property => property.Name, property => (Func<object>)(() => property.GetValue(this)!));

    public int ReloginTryDelay { get => Get<int>(); set => Set(value); }
    public int LoginTimeout { get => Get<int>(); set => Set(value); }
    public bool AcceptACDrops
    {
        get => Get<bool>();
        set
        {
            Set(value);
            drops().Accept(value || AcceptAllDrops, AcceptAllDrops);
        }
    }
    public bool AcceptAllDrops
    {
        get => Get<bool>();
        set
        {
            Set(value);
            if (value && RejectAllDrops)
                RejectAllDrops = false;
            drops().Accept(value || AcceptACDrops, value);
        }
    }
    public bool RejectAllDrops
    {
        get => Get<bool>();
        set
        {
            Set(value);
            if (value && AcceptAllDrops)
                AcceptAllDrops = false;
            drops().RejectAllDrops(value);
        }
    }
    public bool AggroAllMonsters { get => Get<bool>(); set => Set(value); }
    public bool AggroMonsters
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { ProvokeCell = value });
    }
    public bool AttackWithoutTarget { get => Get<bool>(); set => Set(value); }
    public bool AutoRelogin
    {
        get => Get<bool>();
        set => Set(value, new Patch.AutoReloginUpdate { Enabled = value });
    }
    public bool AutoReloginAny { get => Get<bool>(); set => Set(value); }
    public bool RetryRelogin { get => Get<bool>(); set => Set(value); }
    public string CustomGuild
    {
        get => Get<string>();
        set => Set(value, new Patch.SettingsUpdate { CustomGuild = string.IsNullOrEmpty(value) ? null : value });
    }
    public string CustomName
    {
        get => Get<string>();
        set => Set(value, new Patch.SettingsUpdate { CustomName = string.IsNullOrEmpty(value) ? null : value });
    }
    public bool DisableCollisions
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { Collisions = !value });
    }
    public bool DisableDeathAds
    {
        get => Get<bool>();
        set
        {
            Set(value);
            game.Send(Request.CallbackDisableDeathAd(value));
        }
    }
    public bool DisableFX
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { Animations = !value });
    }
    public int MaximumTries { get => Get<int>(); set => Set(value); }
    public int ActionDelay { get => Get<int>(); set => Set(value); }
    public int GuildColor { get => Get<int>(); set => Set(value); }
    public bool HidePlayers
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { HidePlayers = value });
    }
    public int HuntBuffer { get => Get<int>(); set => Set(value); }
    public int HuntDelay { get => Get<int>(); set => Set(value); }
    public bool InfiniteRange
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { InfiniteRange = value });
    }
    public bool LagKiller
    {
        get => Get<bool>();
        set
        {
            lock (renderingChange)
            {
                Set(value);
                var current = Json.Text(game.Send(Request.SettingsGet())?["rendering"]);
                if (current == "minimal" && !scriptSetMinimal)
                    return;
                var rendering = !value ? RenderingMode.Full
                    : CoreBotOptions.AntiLagRendersMinimal(paths.Static<string>("loginInfo.strUsername")) ? RenderingMode.Minimal
                    : RenderingMode.InterfaceOnly;
                game.Send(new Patch.SettingsUpdate { Rendering = rendering, Temporary = true });
                scriptSetMinimal = rendering == RenderingMode.Minimal;
            }
        }
    }
    public int LoadTimeout { get => Get<int>(); set => Set(value); }
    public string? ReloginServer
    {
        get => Get<string>();
        set => Set(value, new Patch.AutoReloginUpdate { Server = value });
    }
    public bool Magnetise
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { EnemyMagnet = value });
    }
    public int NameColor { get => Get<int>(); set => Set(value); }
    public bool PrivateRooms { get => Get<bool>(); set => Set(value); }
    public bool RestPackets { get => Get<bool>(); set => Set(value); }
    public bool SafeRelogin { get => Get<bool>(); set => Set(value); }
    public bool SafeTimings { get => Get<bool>(); set => Set(value); }
    public int SetFPS { get => Get<int>(); set => Set(value); }
    public bool ShowFPS
    {
        get => paths.Get<bool>(GamePaths[nameof(ShowFPS)]);
        set => Set(value);
    }
    public bool SkipCutscenes
    {
        get => Get<bool>();
        set => Set(value, new Patch.SettingsUpdate { SkipCutscenes = value });
    }
    public int WalkSpeed
    {
        get => Get<int>();
        set => Set(value, new Patch.SettingsUpdate { WalkSpeed = value });
    }
    public int PrivateNumber { get => Get<int>(); set => Set(value); }
    public int JoinMapTries { get => Get<int>(); set => Set(value); }
    public int QuestAcceptAndCompleteTries { get => Get<int>(); set => Set(value); }
    public int ReloginTries { get => Get<int>(); set => Set(value); }
    public HuntPriorities HuntPriority { get => Get<HuntPriorities>(); set => Set(value); }

    public void Reset() => ResetToDefault();

    public void ResetToDefault()
    {
        // The regular drop setters also start pickup, which the script may have stopped.
        if (values.ContainsKey(nameof(AcceptACDrops)) || values.ContainsKey(nameof(AcceptAllDrops)))
        {
            drops().ResetAcceptance();
            values.Remove(nameof(AcceptACDrops));
            values.Remove(nameof(AcceptAllDrops));
        }
        if (values.ContainsKey(nameof(RejectAllDrops)))
        {
            drops().ResetRejection();
            values.Remove(nameof(RejectAllDrops));
        }
        foreach (var name in values.Keys.ToArray())
            typeof(IScriptOption).GetProperty(name)!.SetValue(this, Defaults.GetValueOrDefault(name),
                BindingFlags.DoNotWrapExceptions, null, null, null);
        values.Clear();
    }

    public void Save() { }

    internal void Restore(CancellationToken token)
    {
        foreach (var restore in before.Values)
            game.Send(restore, token);
        before.Clear();
    }

    private T Get<T>([CallerMemberName] string name = "") =>
        values.TryGetValue(name, out var value) ? (T)value! : Defaults.TryGetValue(name, out var preset) ? (T)preset : default!;

    private void Set<T>(T value, Patch? patch = null, [CallerMemberName] string name = "")
    {
        values[name] = value;
        if (value is null)
            return;
        if (patch is not null)
        {
            if (!before.ContainsKey(name))
            {
                var original = game.Send(patch is Patch.AutoReloginUpdate ? Request.AutoReloginGet() : Request.SettingsGet());
                before.TryAdd(name, patch.Before(original));
            }
            game.Send(patch);
        }
        else if (GamePaths.TryGetValue(name, out var path))
        {
            paths.Set(path, value);
        }
    }
}
