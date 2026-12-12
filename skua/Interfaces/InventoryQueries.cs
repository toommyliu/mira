using Skua.Core.Models.Items;

namespace Skua.Core.Interfaces;

public interface IItemContainer<T> where T : ItemBase
{
    List<T> Items { get; }
}

public interface ILimitedInventory
{
    int Slots { get; }
    int UsedSlots { get; }
    int FreeSlots => Slots - UsedSlots;
}

public interface ICheckInventory<T> : IItemContainer<T> where T : ItemBase
{
    T? GetItem(int id) => Items?.Find(row => row.ID == id);
    T? GetItem(string name) => Items?.Find(row => row.Name == name);

    bool TryGetItem(int id, out T? item) => (item = GetItem(id)) is not null;
    bool TryGetItem(string name, out T? item) => (item = GetItem(name)) is not null;

    int GetQuantity(int id) => TryGetItem(id, out var item) ? item.Quantity : 0;
    int GetQuantity(string name) => TryGetItem(name, out var item) ? item.Quantity : 0;

    bool IsMaxStack(int id) => TryGetItem(id, out var item) && item.Quantity >= item.MaxStack;
    bool IsMaxStack(string name) => TryGetItem(name, out var item) && item.Quantity >= item.MaxStack;

    private static bool Sufficient(T item, int quantity) =>
        item.Quantity >= quantity || item.Category == ItemCategory.Class;

    bool Contains(int id, int quantity = 1) =>
        quantity == 0 || Items?.Exists(row => row?.ID == id && Sufficient(row, quantity)) == true;

    bool Contains(string name, int quantity = 1) =>
        quantity == 0 || Items?.Exists(row => row is not null && row.Name == name && Sufficient(row, quantity)) == true;

    bool Contains(bool needAll, int quantity, params int[] ids)
    {
        foreach (var id in ids)
            if (Contains(id, quantity) != needAll)
                return !needAll;
        return needAll;
    }

    bool Contains(bool needAll, int quantity, params string[] names)
    {
        foreach (var name in names)
            if (Contains(name, quantity) != needAll)
                return !needAll;
        return needAll;
    }
}

public interface IScriptTempInv : ICheckInventory<ItemBase>;

public interface IScriptInventoryHelper
{
    bool Check(int id, int quantity = 1, bool moveToInventory = true);
    bool Check(string name, int quantity = 1, bool moveToInventory = true);
    bool HasAll(IEnumerable<int> itemIds, int quantity = 1, bool moveToInventory = true);
    bool HasAll(IEnumerable<string> itemNames, int quantity = 1, bool moveToInventory = true);
    bool HasAny(IEnumerable<int> itemIds, int quantity = 1, bool moveToInventory = true);
    bool HasAny(IEnumerable<string> itemNames, int quantity = 1, bool moveToInventory = true);
}
