using System.ComponentModel;
using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

public sealed class Boosts(Game game, Func<IScriptInterface> bot) : IScriptBoost
{
    private static readonly Dictionary<BoostType, (Boost Kind, string Link)> Types = new()
    {
        [BoostType.Gold] = (Boost.Gold, "gboost"),
        [BoostType.Class] = (Boost.ClassPoints, "cpboost"),
        [BoostType.Reputation] = (Boost.Rep, "repboost"),
        [BoostType.Experience] = (Boost.Xp, "xpboost"),
    };

    private readonly object gate = new();
    private readonly Dictionary<BoostType, (bool Use, int Id)> chosen = Types.Keys.ToDictionary(type => type, _ => (false, 0));
    private readonly HashSet<int> registered = [];
    private readonly HashSet<int> kept = [];
    private readonly HashSet<int> owned = [];
    private bool started;
    private bool? enabledBefore;

    public event PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public bool Enabled
    {
        get
        {
            lock (gate) return started;
        }
    }

    public bool UseGoldBoost { get => Get(BoostType.Gold).Use; set => Set(BoostType.Gold, use: value); }
    public bool UseClassBoost { get => Get(BoostType.Class).Use; set => Set(BoostType.Class, use: value); }
    public bool UseReputationBoost { get => Get(BoostType.Reputation).Use; set => Set(BoostType.Reputation, use: value); }
    public bool UseExperienceBoost { get => Get(BoostType.Experience).Use; set => Set(BoostType.Experience, use: value); }
    public int GoldBoostID { get => Get(BoostType.Gold).Id; set => Set(BoostType.Gold, id: value); }
    public int ClassBoostID { get => Get(BoostType.Class).Id; set => Set(BoostType.Class, id: value); }
    public int ReputationBoostID { get => Get(BoostType.Reputation).Id; set => Set(BoostType.Reputation, id: value); }
    public int ExperienceBoostID { get => Get(BoostType.Experience).Id; set => Set(BoostType.Experience, id: value); }

    public bool IsBoostActive(BoostType boost) =>
        game.Send(Request.PlayerHasBoost(Types[boost].Kind))?.GetValue<bool>() == true;

    public void UseBoost(int id) => game.Send(Request.InventoryUse(ItemQuery.ItemId(id)));

    public int GetBoostID(BoostType boostType, bool searchBank = true)
    {
        if (!Types.TryGetValue(boostType, out var type) || !bot().Player.LoggedIn)
            return 0;
        bool Matches(InventoryItem item) => item.Category == ItemCategory.ServerUse
            && string.Equals(item.FileName?.Split("::")[0].Trim(), type.Link, StringComparison.OrdinalIgnoreCase);
        var id = bot().Inventory.Items?.FirstOrDefault(Matches)?.ID ?? 0;
        if (id != 0 || !searchBank)
            return id;
        var bank = bot().Bank;
        if (!bank.Loaded)
            bank.Load();
        id = bank.Items?.FirstOrDefault(Matches)?.ID ?? 0;
        if (id > 0)
            bank.EnsureToInventory(id, false);
        return id;
    }

    public void Start()
    {
        lock (gate)
        {
            if (!started)
            {
                kept.Clear();
                foreach (var item in game.Send(Request.BoostRegistryRegistered())?.AsArray() ?? [])
                    if (item is JsonObject entry && entry["itemId"] is JsonValue id)
                        kept.Add(id.GetValue<int>());
                enabledBefore ??= game.Send(Request.BoostRegistryConfig())?["enabled"]?.GetValue<bool>();
                if (enabledBefore != true)
                    game.Send(Request.BoostRegistryConfigure(enabled: true));
                started = true;
            }
            Sync();
        }
    }

    public void Stop() => Restore(game.Calls);

    public ValueTask StopAsync()
    {
        Stop();
        return ValueTask.CompletedTask;
    }

    private (bool Use, int Id) Get(BoostType type)
    {
        lock (gate) return chosen[type];
    }

    private void Set(BoostType type, bool? use = null, int? id = null)
    {
        lock (gate)
        {
            var (oldUse, oldId) = chosen[type];
            chosen[type] = (use ?? oldUse, id ?? oldId);
            if (started)
                Sync();
        }
    }

    private void Sync()
    {
        var wanted = chosen.Values.Where(boost => boost.Use && boost.Id > 0 && !kept.Contains(boost.Id)).Select(boost => boost.Id).ToHashSet();
        owned.UnionWith(wanted);
        var dropped = registered.Except(wanted).ToArray();
        var added = wanted.Except(registered).Select(ItemQuery.ItemId).ToArray();
        if (dropped.Length > 0)
        {
            game.Send(Request.BoostRegistryUnregister(dropped.Select(ItemQuery.ItemId)));
            owned.ExceptWith(dropped);
        }
        if (added.Length > 0)
            game.Send(Request.BoostRegistryRegister(added));
        registered.Clear();
        registered.UnionWith(wanted);
    }

    internal void Restore(CancellationToken token)
    {
        lock (gate)
        {
            started = false;
            if (owned.Count > 0)
                game.Send(Request.BoostRegistryUnregister(owned.Select(ItemQuery.ItemId)), token);
            owned.Clear();
            registered.Clear();
            if (enabledBefore == false)
                game.Send(Request.BoostRegistryConfigure(enabled: false), token);
            enabledBefore = null;
        }
    }
}
