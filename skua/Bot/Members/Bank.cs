using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

public sealed class Bank(Game game, Paths paths, Func<IScriptInterface> bot) : IScriptBank
{
    internal ItemList Stock { get; } = new(game, paths, GamePath.Bank);

    private IScriptBank Self => this;

    public List<InventoryItem> Items => Stock.All;
    public InventoryItem? GetItem(string name) => Stock.Get(name);
    public InventoryItem? GetItem(int id) => Stock.Get(id);
    public bool Contains(string name, int quantity = 1) => Stock.Contains(name, quantity);
    public bool Contains(int id, int quantity = 1) => Stock.Contains(id, quantity);
    public int Slots => paths.Get<int>(GamePath.BankSlots);
    public int UsedSlots => paths.Get<int>(GamePath.BankCount);
    int ILimitedInventory.FreeSlots => game.TryRead(Request.SkuaBankFreeSlots())?.GetValue<int>() ?? 0;

    public bool Loaded { get; set; }

    public void Open() => game.Send(Request.BankOpen());

    public void Load(bool waitForLoad = true) => Loaded = game.Send(Request.BankLoad())?.GetValue<bool>() ?? false;

    public bool Swap(string invItem, string bankItem) =>
        bot().Inventory.TryGetItem(invItem, out InventoryItem? inventory) && Self.TryGetItem(bankItem, out InventoryItem? bank) && Swap(inventory!, bank!);

    public bool Swap(int invItem, int bankItem) =>
        bot().Inventory.TryGetItem(invItem, out InventoryItem? inventory) && Self.TryGetItem(bankItem, out InventoryItem? bank) && Swap(inventory!, bank!);

    public bool Swap(InventoryItem invItem, InventoryItem bankItem) =>
        game.Send(Request.BankSwap(ItemQuery.ItemId(invItem.ID), ItemQuery.ItemId(bankItem.ID)))?.GetValue<bool>() == true;

    public bool EnsureSwap(string invItem, string bankItem, bool loadBank = true) => Ensure(loadBank, () => Swap(invItem, bankItem));

    public bool EnsureSwap(int invItem, int bankItem, bool loadBank = true) => Ensure(loadBank, () => Swap(invItem, bankItem));

    public bool ToInventory(InventoryItem item) =>
        game.Send(Request.BankWithdraw(ItemQuery.ItemId(item.ID)))?.GetValue<bool>() == true;

    public bool EnsureToInventory(string name, bool loadBank = true) =>
        Ensure(loadBank, () => Self.TryGetItem(name, out InventoryItem? item) && ToInventory(item!)) || bot().Inventory.Contains(name);

    public bool EnsureToInventory(int id, bool loadBank = true) =>
        Ensure(loadBank, () => Self.TryGetItem(id, out InventoryItem? item) && ToInventory(item!)) || bot().Inventory.Contains(id);

    public bool HasSpaceFor(InventoryItem bankItem, InventoryItem invItem) =>
        !bool.TryParse(game.Send<string>(Request.CallbackInventoryHasSpaceFor(JsonConvert.SerializeObject(bankItem), 1, false, JsonConvert.SerializeObject(invItem))), out var space) || space;

    private bool Ensure(bool loadBank, Func<bool> attempt)
    {
        // The host owns the bank snapshot and clears it on a server change.
        if (loadBank)
            Load();
        var options = bot().Options;
        for (var tries = 0; tries < options.MaximumTries && !bot().ShouldExit && bot().Player.Playing; tries++)
        {
            if (attempt())
                return true;
            bot().Sleep(options.ActionDelay);
        }
        return false;
    }
}
