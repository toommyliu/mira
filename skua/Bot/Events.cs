using System.Text.Json.Nodes;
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
            switch (packet.SelectToken("params.type")?.ToString(), packet.SelectToken("params.dataObj"))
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

    internal void Sent(string packet)
    {
        var parts = packet.Split('%');
        if (parts.Length < 4)
            return;
        switch (parts[3])
        {
            case "moveToCell" when parts.Length > 6 && parts[5].Length > 0 && parts[6].Length > 0:
                CellMoved(bot().Map.Name, parts[5], parts[6]);
                break;
            case "buyItem" when parts.Length > 7 && int.TryParse(parts[5], out var itemId) && int.TryParse(parts[6], out var shopId)
                && int.TryParse(parts[7], out var shopItemId):
                Raise(nameof(TryBuyItem), shopId, itemId, shopItemId);
                break;
            case "acceptQuest" when parts.Length > 5 && int.TryParse(parts[5], out var questId):
                Raise(nameof(QuestAccepted), questId);
                break;
            case "cmd" when parts.Length > 5 && parts[5] == "logout":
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
            case "dropItem" when data["items"] is { } items:
                foreach (var (id, row) in ItemRows(items))
                    if (ReadDrop(id, row) is { } drop)
                        Dropped(drop, false, 0);
                break;
            case "addItems" when data["items"] is { } added:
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

    private static IEnumerable<(int Id, JObject Row)> ItemRows(JToken items)
    {
        foreach (var entry in items)
        {
            var property = entry as JProperty;
            if ((property?.Value ?? entry) is not JObject row)
                continue;
            var value = row["ItemID"];
            if (value is { Type: JTokenType.Integer or JTokenType.String }
                && int.TryParse(value.ToString(), out var id) && id > 0)
            {
                yield return (id, row);
                continue;
            }
            if (!int.TryParse(property?.Name, out id) || id <= 0)
                continue;
            if (value is not null)
            {
                // An invalid ItemID would fail deserialization. Keep the original packet intact for scripts.
                row = (JObject)row.DeepClone();
                row["ItemID"] = id;
            }
            yield return (id, row);
        }
    }

    private InventoryItem? ReadDrop(int id, JObject row)
    {
        InventoryItem drop;
        try
        {
            drop = row.ToObject<InventoryItem>()!;
        }
        catch (Exception error) when (error is JsonException or InvalidCastException)
        {
            Faults.Failed("dropItem", error);
            return null;
        }
        drop.ID = id;
        if (!string.IsNullOrEmpty(drop.Name))
            return drop;

        try
        {
            // The pending stack knows the item definition, but its quantity can span several offers.
            var pending = game.Send(Request.DropsItem(ItemQuery.ItemId(id))) as JsonObject;
            if (pending?["itemId"] is JsonValue key && key.TryGetValue<int>(out var itemId) && itemId == id
                && pending["name"] is JsonValue label && label.TryGetValue<string>(out var name))
                drop.Name = name.Trim();
        }
        catch (MiraException)
        {
            // The offer may have expired before the lookup.
        }
        return drop;
    }

    private sealed record AddedItems(List<InventoryItem>? Inventory, List<ItemBase>? Temporary, List<InventoryItem>? Bank);

    private (ItemBase? Held, InventoryItem? Bank) FindAddedItem(int id, JObject row)
    {
        var charItemId = 0;
        if (row["CharItemID"] is { Type: not JTokenType.Null } key && !int.TryParse(key.ToString(), out charItemId))
            return default;
        bool Matches(InventoryItem item) => item.ID == id && (charItemId <= 0 || item.CharItemID == charItemId);

        // The same ItemID can have independent stacks in the bag and bank.
        if (Flag(row["bBank"]) != true)
        {
            try
            {
                var json = game.Send<string>(Request.CallbackFindAddedItem(id));
                var rows = json is null ? null : JsonConvert.DeserializeObject<AddedItems>(json);
                if (rows?.Inventory?.Find(Matches) is { } held)
                    return (held, null);
                if (charItemId <= 0 && rows?.Temporary?.Find(item => item.ID == id) is { } temporary)
                    return (temporary, null);
                if (rows?.Bank is { } bank)
                    return (null, bank.Find(Matches));
            }
            catch (Exception error) when (error is MiraException or JsonException or InvalidCastException)
            {
                // A malformed stack can hide a match in a later container.
            }

            if (charItemId <= 0 && bot().TempInv.GetItem(id) is { } item)
                return (item, null);
        }

        try
        {
            return (null, Members.ItemList.WithId<InventoryItem>(game, GamePath.Bank, id).Find(Matches));
        }
        catch (InvalidCastException)
        {
            return default;
        }
    }

    private void Added(JToken items)
    {
        var unresolved = false;
        foreach (var (id, row) in ItemRows(items))
        {
            var (held, banked) = FindAddedItem(id, row);
            if (held is not null)
            {
                if (string.IsNullOrEmpty(held.Name) && row["sName"] is { Type: JTokenType.String } name)
                    held.Name = name.ToString().Trim();
                if (row["iQtyNow"] is { Type: JTokenType.Integer or JTokenType.String } quantity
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
