using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;
using Skua.Core.Models.Shops;

namespace Mira.Skua.Bot.Members;

public sealed class Inventory(Game game, Paths paths, Func<IScriptInterface> bot) : IScriptInventory
{
    private readonly ItemList items = new(game, paths, "world.myAvatar.items");

    private IScriptInventory Self => this;

    public List<InventoryItem> Items => items.All;
    public InventoryItem? GetItem(string name) => items.Get(name);
    public InventoryItem? GetItem(int id) => items.Get(id);
    public bool Contains(string name, int quantity = 1) => items.Contains(name, quantity);
    public bool Contains(int id, int quantity = 1) => items.Contains(id, quantity);
    public int Slots => paths.Get<int>("world.myAvatar.objData.iBagSlots");

    public int UsedSlots => game.Send<int>(Request.CallbackInventoryBagUsedSlots());
    int ILimitedInventory.FreeSlots => game.Send(Request.SkuaBagFreeSlots())?.GetValue<int>() ?? 0;
    public bool HasCategories => game.Send<bool>(Request.CallbackHasInventoryCategories());
    public int MiscSlots => game.Send<int>(Request.CallbackInventoryMiscSlots());
    public int MiscUsedSlots => game.Send<int>(Request.CallbackInventoryMiscUsedSlots());
    public int MiscFreeSlots => game.Send(Request.SkuaMiscFreeSlots())?.GetValue<int>() ?? 0;

    public string GetPool(ItemBase item) => game.Send<string>(Request.CallbackInventoryPool(JsonConvert.SerializeObject(item))) ?? "bag";

    public bool HasSpaceFor(ItemBase item, int quantity = 1) =>
        !bool.TryParse(game.Send<string>(Request.CallbackInventoryHasSpaceFor(JsonConvert.SerializeObject(item), quantity, item is ShopItem)), out var space) || space;

    public bool CanBank(InventoryItem item) => item.Category != ItemCategory.Class || !HasCategories;

    public bool IsFavorited(int itemId) => game.Send<bool>(Request.CallbackIsFavoriteItem(itemId));

    public void EquipItem(int id) => game.Send(Request.InventoryEquip(ItemQuery.ItemId(id)));

    public void EquipUsableItem(InventoryItem? item)
    {
        if (item is not null)
            EquipItem(item.ID);
    }

    public bool ToBank(InventoryItem item) =>
        CanBank(item) && game.Send(Request.BankDeposit(ItemQuery.ItemId(item.ID)))?.GetValue<bool>() == true;

    public bool EnsureToBank(string name) => Self.TryGetItem(name, out InventoryItem? item) && EnsureDeposit(bot(), this, item!, () => !Self.Contains(name));

    public bool EnsureToBank(int id) => Self.TryGetItem(id, out InventoryItem? item) && EnsureDeposit(bot(), this, item!, () => !Self.Contains(id));

    internal static bool EnsureDeposit(IScriptInterface bot, ICanBank from, InventoryItem item, Func<bool> done)
    {
        if (!bot.Inventory.CanBank(item))
            return false;
        var options = bot.Options;
        for (var attempt = 0; !from.ToBank(item) && !bot.ShouldExit && bot.Player.Playing && ++attempt < options.MaximumTries;)
            bot.Sleep(options.ActionDelay);
        return done();
    }
}
