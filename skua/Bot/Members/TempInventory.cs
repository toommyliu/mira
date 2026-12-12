using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

public sealed class TempInventory(IFlashUtil flash) : IScriptTempInv
{
    private readonly ItemList<ItemBase> items = new(flash, "world.myAvatar.tempitems");

    public List<ItemBase> Items => items.All;
    public ItemBase? GetItem(string name) => items.Get(name);
    public ItemBase? GetItem(int id) => items.Get(id);
    public int GetQuantity(string name) => items.Quantity(name);
    public int GetQuantity(int id) => items.Quantity(id);
    public bool Contains(string name, int quantity = 1) => items.Contains(name, quantity);
    public bool Contains(int id, int quantity = 1) => items.Contains(id, quantity);
}
