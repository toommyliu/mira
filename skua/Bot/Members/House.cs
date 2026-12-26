using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

internal sealed class House(Game game, Paths paths, IScriptInterface bot)
    : AvatarItems<InventoryItem>(game, paths, "world.myAvatar.houseitems"), IScriptHouseInv
{
    public int Slots => Paths.Get<int>("world.myAvatar.objData.iHouseSlots");
    public int UsedSlots => Paths.Get<int>("world.myAvatar.houseitems.length");
    int ILimitedInventory.FreeSlots => Game.TryRead(Request.SkuaHouseFreeSlots())?.GetValue<int>() ?? 0;

    public bool ToBank(InventoryItem item)
    {
        if (!bot.Inventory.CanBank(item))
            return false;

        bot.Send.Packet($"%xt%zm%bankFromInv%{bot.Map.RoomID}%{item.ID}%{item.CharItemID}%");
        bot.Wait.ForHouseInventoryToBank(item.Name);
        return !bot.House.Contains(item.Name);
    }

    public bool EnsureToBank(string name) =>
        bot.House.GetItem(name) is { } item && Inventory.EnsureDeposit(bot, this, item, () => !bot.House.Contains(name));

    public bool EnsureToBank(int id) => GetItem(id) is { } item && Inventory.EnsureDeposit(bot, this, item, () => !Contains(id));
}
