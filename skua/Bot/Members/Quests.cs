using System.Text.Json;
using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models.Quests;

namespace Mira.Skua.Bot.Members;

public sealed class Quests(Game game, Paths paths, Func<IScriptInterface> bot) : IScriptQuest
{
    private readonly Dictionary<int, int> registered = [];
    private readonly Dictionary<int, Registered> kept = [];
    private readonly HashSet<int> touched = [];
    private JsonNode? configBefore;
    private bool configured;

    private IScriptInterface Bot => bot();

    public event System.ComponentModel.PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public int RegisterCompleteInterval { get; set; } = 2000;
    public List<Quest> Tree => paths.Get<Dictionary<int, Quest>>("world.questTree", []).Values.ToList();
    public List<Quest> Active => Read(Request.CallbackActiveQuests());
    public List<Quest> Completed => Read(Request.CallbackCompletedQuests());
    public Dictionary<int, QuestData> CachedDictionary { get; set; } = [];
    public List<QuestData> Cached
    {
        get => [.. CachedDictionary.Values];
        set => CachedDictionary = value?.ToDictionary(quest => quest.ID) ?? [];
    }
    public IEnumerable<int> Registered => registered.Keys;
    public IReadOnlyDictionary<int, int> RegisteredRewards => registered;

    private List<Quest> Read(Request request)
    {
        try
        {
            return game.Send<List<Quest>>(request) ?? [];
        }
        catch
        {
            return [];
        }
    }

    public void LoadCachedQuests() => throw Unsupported.Member("Quests.LoadCachedQuests");

    public List<QuestData> GetCachedQuests(int start, int count) => throw Unsupported.Member("Quests.GetCachedQuests");

    public List<QuestData> GetCachedQuests(params int[] ids) => throw Unsupported.Member("Quests.GetCachedQuests");

    public void RegisterQuests(params int[] ids) => RegisterQuests(ids.Select(id => (id, -1)).ToArray());

    public void RegisterQuests(params (int questId, int rewardId)[] quests)
    {
        foreach (var (quest, reward) in quests)
            registered[quest] = reward;
        touched.UnionWith(quests.Select(entry => entry.questId).Where(kept.ContainsKey));
        game.Send(Request.QuestRegistryRegister(quests.Select(entry =>
            new Registered(entry.questId, entry.rewardId > 0 ? entry.rewardId : null))));
        configured = true;
        game.Send(Request.QuestRegistryConfigure(enabled: true));
    }

    public void UnregisterQuests(params int[] ids)
    {
        touched.UnionWith(ids.Where(kept.ContainsKey));
        game.Send(Request.QuestRegistryUnregister(ids));
        foreach (var id in ids)
            registered.Remove(id);
    }

    public void UnregisterAllQuests() => UnregisterAllQuests(game.Calls);

    private void UnregisterAllQuests(CancellationToken token)
    {
        var owned = registered.Keys.Where(id => !kept.ContainsKey(id)).ToArray();
        if (owned.Length > 0)
            game.Send(Request.QuestRegistryUnregister(owned), token);
        registered.Clear();
    }

    internal void Remember()
    {
        foreach (var quest in game.Send(Request.QuestRegistryRegistered())?.AsArray() ?? [])
            if (quest?.Deserialize<Registered>(Json.Options) is { } entry)
                kept[entry.QuestId] = entry;
        configBefore = game.Send(Request.QuestRegistryConfig());
    }

    internal void Restore(CancellationToken token)
    {
        UnregisterAllQuests(token);
        if (touched.Count > 0)
            game.Send(Request.QuestRegistryRegister(touched.Select(id => kept[id])), token);
        touched.Clear();
        if (configured && configBefore?["enabled"] is { } enabled)
            game.Send(Request.QuestRegistryConfigure(enabled: enabled.GetValue<bool>()), token);
    }

    public void Load(params int[] ids) => game.Send(Request.QuestsLoadBatch(ids));

    public Quest? EnsureLoad(int id)
    {
        Load(id);
        return Loaded(id);
    }

    public bool TryGetQuest(int id, out Quest? quest) => (quest = Loaded(id)) is not null;

    private Quest? Loaded(int id) => paths.Get<Quest?>($"world.questTree.{id}", null);

    public bool Accept(int id) => game.Send(Request.QuestsAccept(id))?.GetValue<bool>() == true || IsInProgress(id);

    public void Accept(params int[] ids)
    {
        foreach (var id in ids)
        {
            Accept(id);
            Bot.Sleep(Bot.Options.ActionDelay);
        }
    }

    public bool EnsureAccept(int id) => Retry(() => Accept(id), () => IsInProgress(id));

    public void EnsureAccept(params int[] ids)
    {
        foreach (var id in ids)
        {
            EnsureAccept(id);
            Bot.Sleep(Bot.Options.ActionDelay);
        }
    }

    public bool CanComplete(int id) => game.Send(Request.QuestsCanComplete(id))?.GetValue<bool>() == true;

    public bool CanCompleteFullCheck(int id) => CanComplete(id);

    public bool Complete(int id, int itemId = -1, bool special = false) =>
        game.Send(Request.QuestsComplete(id, turnIns: 1, rewardItemId: itemId > 0 ? itemId : null))?.GetValue<bool>() == true
        || !IsInProgress(id);

    public void Complete(params int[] ids)
    {
        foreach (var id in ids)
        {
            Complete(id);
            Bot.Sleep(Bot.Options.ActionDelay);
        }
    }

    public bool EnsureComplete(int id, int itemId = -1, bool special = false) =>
        id != 0 && Retry(() => Complete(id, itemId, special), () => !IsInProgress(id));

    public void EnsureComplete(params int[] ids)
    {
        foreach (var id in ids)
        {
            EnsureComplete(id);
            Bot.Sleep(Bot.Options.ActionDelay);
        }
    }

    public bool IsInProgress(int id) => game.Send(Request.QuestsInProgress(id))?.GetValue<bool>() == true;

    public bool IsAvailable(int id) => game.Send(Request.QuestsAvailable(id))?.GetValue<bool>() == true;

    public bool IsDailyComplete(int id) => EnsureLoad(id) is { } quest && IsDailyComplete(quest);

    public bool IsDailyComplete(Quest quest) => paths.Call<int>("world.getAchievement", quest.Field, quest.Index) > 0;

    public bool IsUnlocked(int id) => EnsureLoad(id) is { } quest && IsUnlocked(quest);

    public bool IsUnlocked(Quest quest) => quest.Slot < 0 || paths.Call<int>("world.getQuestValue", quest.Slot) >= quest.Value - 1;

    public bool HasBeenCompleted(int id) => EnsureLoad(id) is { } quest && HasBeenCompleted(quest);

    public bool HasBeenCompleted(Quest quest) => quest.Slot < 0 || paths.Call<int>("world.getQuestValue", quest.Slot) >= quest.Value;

    public bool UpdateQuest(int id)
    {
        if (EnsureLoad(id) is not { } quest)
            return false;
        UpdateQuest(quest.Value, quest.Slot);
        return true;
    }

    public void UpdateQuest(int value, int slot) =>
        Bot.Send.ClientPacket("{\"t\":\"xt\",\"b\":{\"r\":-1,\"o\":{\"cmd\":\"updateQuest\",\"iValue\":" + value + ",\"iIndex\":" + slot + "}}}", "json");

    private bool Retry(Action attempt, Func<bool> done)
    {
        for (var tries = 0; tries < Bot.Options.QuestAcceptAndCompleteTries && !Bot.ShouldExit; tries++)
        {
            attempt();
            if (done())
                return true;
            Bot.Sleep(Bot.Options.ActionDelay);
        }
        return done();
    }
}
