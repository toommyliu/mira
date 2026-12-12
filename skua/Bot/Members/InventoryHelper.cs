using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

internal sealed class InventoryHelper(IScriptInventory bag, Bank bank, IScriptTempInv temp, IScriptHouseInv house)
    : IScriptInventoryHelper
{
    public bool Check(string name, int quantity = 1, bool moveToInventory = true) =>
        temp.Contains(name, quantity) || bag.Contains(name, quantity)
        || FromBank(bank.Stock.Available(name), quantity, moveToInventory, () => bag.GetQuantity(name))
        || house.Contains(name);

    public bool Check(int id, int quantity = 1, bool moveToInventory = true) =>
        temp.Contains(id, quantity) || bag.Contains(id, quantity)
        || FromBank(bank.Stock.Available(id), quantity, moveToInventory, () => bag.GetQuantity(id))
        || house.Contains(id);

    private bool FromBank(InventoryItem? item, int quantity, bool move, Func<int> inBag)
    {
        if (item is null)
            return false;
        if (!move)
            return item.Quantity >= quantity;
        bank.ToInventory(item);
        return inBag() >= quantity;
    }

    public bool HasAll(IEnumerable<string> itemNames, int quantity = 1, bool moveToInventory = true) =>
        CheckGroup(itemNames, item => item.Name, quantity, moveToInventory, all: true);

    public bool HasAny(IEnumerable<string> itemNames, int quantity = 1, bool moveToInventory = true) =>
        CheckGroup(itemNames, item => item.Name, quantity, moveToInventory, all: false);

    public bool HasAll(IEnumerable<int> itemIds, int quantity = 1, bool moveToInventory = true) =>
        CheckGroup(itemIds, item => item.ID, quantity, moveToInventory, all: true);

    public bool HasAny(IEnumerable<int> itemIds, int quantity = 1, bool moveToInventory = true) =>
        CheckGroup(itemIds, item => item.ID, quantity, moveToInventory, all: false);

    private bool CheckGroup<TKey>(IEnumerable<TKey> keys, Func<ItemBase, TKey> key, int quantity, bool move, bool all)
        where TKey : notnull
    {
        // A lazy request can depend on inventory state that a withdrawal changes.
        var requested = keys as TKey[] ?? keys.ToArray();
        if (requested.Length == 0)
            return true;

        bank.Load();
        var stored = bank.Items.ToDictionary(item => key(item));
        var carried = bag.Items.ToDictionary(key);
        var temporary = temp.Items.ToDictionary(key);
        var furniture = house.Items.ToDictionary(key);

        bool Has(TKey id)
        {
            if (carried.GetValueOrDefault(id)?.Quantity >= quantity || temporary.GetValueOrDefault(id)?.Quantity >= quantity)
                return true;
            if (stored.TryGetValue(id, out var item) && item.Quantity >= quantity)
            {
                if (move)
                    bank.ToInventory(item);
                return true;
            }
            return furniture.GetValueOrDefault(id)?.Quantity >= quantity;
        }

        foreach (var id in requested)
            if (Has(id) != all)
                return !all;
        return all;
    }
}
