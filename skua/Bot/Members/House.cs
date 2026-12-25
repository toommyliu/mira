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

    public bool EnsureToBank(string name) => Ensure(bot.House.GetItem(name), () => bot.House.Contains(name));

    public bool EnsureToBank(int id) => Ensure(GetItem(id), () => Contains(id));

    private bool Ensure(InventoryItem? item, Func<bool> present)
    {
        if (item is null || !bot.Inventory.CanBank(item))
            return false;

        var options = bot.Options;
        for (var attempt = 1; !ToBank(item) && !bot.ShouldExit && bot.Player.Playing && attempt < options.MaximumTries; attempt++)
            bot.Sleep(options.ActionDelay);
        return !present();
    }
}
