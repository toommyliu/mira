using CommunityToolkit.Mvvm.Messaging;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Messaging;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot;

public sealed class Events(Game game, Func<IScriptInterface> bot) : IScriptEvent
{
    private const int GameEvents = (int)MessageChannels.GameEvents;

    private readonly object gate = new();
    private readonly Dictionary<string, Delegate> handlers = [];

    public event LogoutEventHandler? Logout { add => Add(nameof(Logout), value); remove => Remove(nameof(Logout), value); }
    public event PlayerDeathEventHandler? PlayerDeath { add => Add(nameof(PlayerDeath), value); remove => Remove(nameof(PlayerDeath), value); }
    public event MonsterKilledEventHandler? MonsterKilled { add => Add(nameof(MonsterKilled), value); remove => Remove(nameof(MonsterKilled), value); }
    public event QuestAcceptedEventHandler? QuestAccepted { add => Add(nameof(QuestAccepted), value); remove => Remove(nameof(QuestAccepted), value); }
    public event QuestTurnInEventHandler? QuestTurnedIn { add => Add(nameof(QuestTurnedIn), value); remove => Remove(nameof(QuestTurnedIn), value); }
    public event MapChangedEventHandler? MapChanged { add => Add(nameof(MapChanged), value); remove => Remove(nameof(MapChanged), value); }
    public event CellChangedEventHandler? CellChanged { add => Add(nameof(CellChanged), value); remove => Remove(nameof(CellChanged), value); }
    public event ReloginTriggeredEventHandler? ReloginTriggered { add => throw Unsupported.Member("Events.ReloginTriggered"); remove { } }
    public event ExtensionPacketEventHandler? ExtensionPacketReceived { add => Add(nameof(ExtensionPacketReceived), value); remove => Remove(nameof(ExtensionPacketReceived), value); }
    public event AFKEventHandler? PlayerAFK { add => Add(nameof(PlayerAFK), value); remove => Remove(nameof(PlayerAFK), value); }
    public event TryBuyItemHandler? TryBuyItem { add => Add(nameof(TryBuyItem), value); remove => Remove(nameof(TryBuyItem), value); }
    public event CounterAttackHandler? CounterAttack { add => Counters.Changed += value; remove => Counters.Changed -= value; }
    public event ItemDroppedHandler? ItemDropped { add => Add(nameof(ItemDropped), value); remove => Remove(nameof(ItemDropped), value); }
    public event ItemSoldHandler? ItemSold { add => Add(nameof(ItemSold), value); remove => Remove(nameof(ItemSold), value); }
    public event ItemBoughtHandler? ItemBought { add => Add(nameof(ItemBought), value); remove => Remove(nameof(ItemBought), value); }
    public event ItemAddedToBankHandler? ItemAddedToBank { add => Add(nameof(ItemAddedToBank), value); remove => Remove(nameof(ItemAddedToBank), value); }
    public event ScriptStoppingHandler? ScriptStopping { add => Add(nameof(ScriptStopping), value); remove => Remove(nameof(ScriptStopping), value); }
    public event RunToAreaHandler? RunToArea { add => Add(nameof(RunToArea), value); remove => Remove(nameof(RunToArea), value); }

    internal CounterAttacks Counters => game.Counters;

    private static IMessenger Messenger => StrongReferenceMessenger.Default;

    public void ClearHandlers()
    {
        Counters.ClearHandlers();
        lock (gate)
        {
            var stopping = handlers.GetValueOrDefault(nameof(ScriptStopping));
            handlers.Clear();
            if (stopping is not null)
                handlers[nameof(ScriptStopping)] = stopping;
        }
    }

    internal void Extension(JObject packet)
    {
        try
        {
            var parameters = packet["params"] as JObject;
            switch (parameters?["type"]?.ToString(), parameters?["dataObj"])
            {
                case ("json", JObject data):
                    Json(data);
                    break;
                case ("str", JArray { Count: > 0 } data):
                    Text(data);
                    break;
            }
        }
        catch (Exception error) when (error is not OperationCanceledException)
        {
            Faults.Failed("packet", error);
        }
        Raise(nameof(ExtensionPacketReceived), packet);
    }

    internal void Sent(ReadOnlySpan<char> packet)
    {
        // The final range absorbs any extra fields after the last one we read.
        Span<Range> parts = stackalloc Range[9];
        var count = packet.Split(parts, '%');
        if (count < 4)
            return;
        switch (packet[parts[3]])
        {
            case "moveToCell" when count > 6 && packet[parts[5]].Length > 0 && packet[parts[6]].Length > 0:
                CellMoved(bot().Map.Name, packet[parts[5]].ToString(), packet[parts[6]].ToString());
                break;
            case "buyItem" when count > 7
                && int.TryParse(packet[parts[5]], out var itemId)
                && int.TryParse(packet[parts[6]], out var shopId)
                && int.TryParse(packet[parts[7]], out var shopItemId):
                Raise(nameof(TryBuyItem), shopId, itemId, shopItemId);
                break;
            case "acceptQuest" when count > 5 && int.TryParse(packet[parts[5]], out var questId):
                Raise(nameof(QuestAccepted), questId);
                break;
            case "cmd" when count > 5 && packet[parts[5]] is "logout":
                Raise(nameof(Logout));
                break;
        }
    }

    internal event Action<string>? Commands;
    internal AutoResetEvent Bought { get; } = new(false);
    internal AutoResetEvent Sold { get; } = new(false);
    internal AutoResetEvent BankLoaded { get; } = new(false);

    private void Json(JObject data)
    {
        var command = data.Value<string>("cmd");
        if (command is not null)
            Commands?.Invoke(command);
        switch (command)
        {
            case "event" when data.SelectToken("args.zoneSet")?.ToString() is { } zone:
                Raise(nameof(RunToArea), zone);
                break;
            case "moveToArea":
                var map = data.Value<string>("strMapName") ?? string.Empty;
                bot().Map.FilePath = data.Value<string>("strMapFileName") ?? string.Empty;
                bot().Map.LastMap = map;
                Raise(nameof(MapChanged), map);
                break;
            case "ct" when data["p"] is JObject players:
                var combat = (Members.Combat)bot().Combat;
                var pause = combat.AttackPause;
                if (pause is null && !Subscribed(nameof(PlayerDeath)))
                    break;
                if (!PlayerDied(players))
                    break;
                if (pause is not null)
                    combat.ResumeAttacks(pause);
                Raise(nameof(PlayerDeath));
                break;
            case "sellItem":
                var sold = (CharItemID: data.Value<int>("CharItemID"), Quantity: data.Value<int>("iQty"), Now: data.Value<int>("iQtyNow"),
                    Amount: data.Value<int>("intAmount"), Coins: data.Value<int>("bCoins") == 1);
                Sold.Set();
                Messenger.Send(new ItemSoldMessage(sold.CharItemID, sold.Quantity, sold.Now, sold.Amount, sold.Coins));
                Raise(nameof(ItemSold), sold.CharItemID, sold.Quantity, sold.Now, sold.Amount, sold.Coins);
                break;
            case "buyItem" when data.Value<int>("bitSuccess") == 1
                && data["CharItemID"] is { Type: JTokenType.Integer or JTokenType.String } id
                && int.TryParse(id.ToString(), out var charItemId) && charItemId > 0:
                Bought.Set();
                Messenger.Send(new ItemBoughtMessage(charItemId));
                Raise(nameof(ItemBought), charItemId);
                break;
            case "dropItem" when data["items"] is JObject items:
                foreach (var item in items.Properties())
                    if (ReadDrop(item.Value) is { ID: > 0 } drop)
                        Dropped(drop, false, 0);
                break;
            case "addItems" when data["items"] is JObject added:
                Added(added);
                break;
            case "getDrop" when Flag(data["bBank"]) is bool bank
                && (bank ? Subscribed(nameof(ItemAddedToBank)) : PickedUp is not null)
                && Flag(data["bSuccess"]) == true && int.TryParse(data["ItemID"]?.ToString(), out var itemId) && itemId > 0:
                if (!bank)
                    PickedUp?.Invoke(itemId);
                else if (bot().Bank.GetItem(itemId) is { } banked)
                    Raise(nameof(ItemAddedToBank), banked, data.Value<int>("iQtyNow"));
                break;
            case "addGoldExp" when data.Value<string>("typ") == "m":
                Raise(nameof(MonsterKilled), data.Value<int>("id"));
                break;
            case "ccqr" when data.Value<int>("bSuccess") == 1:
                Raise(nameof(QuestTurnedIn), data.Value<int>("QuestID"));
                break;
            case "loadBank":
                BankLoaded.Set();
                Messenger.Send(new BankLoadedMessage());
                break;
        }
    }

    private bool PlayerDied(JObject players)
    {
        string? username = null;
        foreach (var (name, data) in players)
        {
            if (data is not JObject player || player.Value<int?>("intHP") != 0)
                continue;
            username ??= bot().Player.Username.ToLowerInvariant();
            if (name == username)
                return true;
        }
        return false;
    }

    private static bool? Flag(JToken? value) => value?.ToString() switch
    {
        null or "0" => false,
        "1" => true,
        var text => bool.TryParse(text, out var flag) ? flag : null,
    };

    private void Text(JArray data)
    {
        if (data[0].ToString() == "uotls" && data.Count > 3 && data[3].ToString() == "afk:true" && Subscribed(nameof(PlayerAFK))
            && string.Equals(data[2].ToString(), bot().Player.Username, StringComparison.OrdinalIgnoreCase))
            Raise(nameof(PlayerAFK));
    }

    private static InventoryItem? ReadDrop(JToken row)
    {
        try
        {
            return row.ToObject<InventoryItem>();
        }
        catch (Exception error) when (error is JsonException or InvalidCastException)
        {
            Faults.Failed("dropItem", error);
            return null;
        }
    }

    private sealed record AddedItems(List<InventoryItem>? Inventory, List<ItemBase>? Temporary, List<InventoryItem>? Bank);

    private (ItemBase? Held, InventoryItem? Bank) FindAddedItem(int id)
    {
        var script = bot();
        try
        {
            var json = game.Send<string>(Request.CallbackFindAddedItem(id));
            var rows = json is null ? null : JsonConvert.DeserializeObject<AddedItems>(json);
            var held = (ItemBase?)rows?.Inventory?.Find(item => item.ID == id) ?? rows?.Temporary?.Find(item => item.ID == id);
            if (held is not null)
                return (held, null);
            if (rows?.Bank is { } bank)
                return (null, bank.Find(item => item.ID == id));
        }
        catch (Exception error) when (error is MiraException or JsonException or InvalidCastException)
        {
            // A malformed stack can hide a match in a later container.
        }

        if (script.TempInv.GetItem(id) is { } item)
            return (item, null);
        try
        {
            return (null, script.Bank.GetItem(id));
        }
        catch (InvalidCastException)
        {
            return default;
        }
    }

    private void Added(JObject items)
    {
        var unresolved = false;
        foreach (var item in items.Properties())
        {
            if (!int.TryParse(item.Name, out var id))
                continue;
            var (held, banked) = FindAddedItem(id);
            if (held is not null)
            {
                if (item.Value is JObject row && row["iQtyNow"] is { Type: JTokenType.Integer or JTokenType.String } quantity
                    && int.TryParse(quantity.ToString(), out var count) && count >= 0)
                    Dropped(held, true, count);
                else
                    unresolved = true;
            }
            else if (banked is not null)
                Raise(nameof(ItemAddedToBank), banked, banked.Quantity);
            else
                unresolved = true;
        }
        if (unresolved)
            UnresolvedAdditions?.Invoke();
    }

    internal event CellChangedEventHandler? Movement;
    internal event ItemDroppedHandler? Loot;
    internal event Action<int>? PickedUp;
    internal event Action? UnresolvedAdditions;

    private void CellMoved(string map, string cell, string pad)
    {
        Movement?.Invoke(map, cell, pad);
        Messenger.Send(new CellChangedMessage(map, cell, pad), GameEvents);
        Raise(nameof(CellChanged), map, cell, pad);
    }

    private void Dropped(ItemBase item, bool addedToInventory, int quantityNow)
    {
        Loot?.Invoke(item, addedToInventory, quantityNow);
        Messenger.Send(new ItemDroppedMessage(item, addedToInventory, quantityNow), GameEvents);
        Raise(nameof(ItemDropped), item, addedToInventory, quantityNow);
    }

    internal void Stopping(Exception? error) => Raise(nameof(ScriptStopping), error);

    private void Raise(string name, params object?[] args)
    {
        Delegate? handler;
        lock (gate) handler = handlers.GetValueOrDefault(name);
        Faults.Invoke(name, handler, args);
    }

    private bool Subscribed(string name)
    {
        lock (gate) return handlers.ContainsKey(name);
    }

    private void Add(string name, Delegate? value)
    {
        lock (gate) handlers[name] = Delegate.Combine(handlers.GetValueOrDefault(name), value)!;
    }

    private void Remove(string name, Delegate? value)
    {
        lock (gate)
        {
            var left = Delegate.Remove(handlers.GetValueOrDefault(name), value);
            if (left is null) handlers.Remove(name); else handlers[name] = left;
        }
    }
}
