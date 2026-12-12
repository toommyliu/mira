using Skua.Core.Models.Items;

namespace Skua.Core.Interfaces;

public interface ICheckEquipped : ICanBank
{
    bool IsEquipped(int id) => TryGetItem(id, out var item) && item.Equipped;
    bool IsEquipped(string name) => TryGetItem(name, out var item) && item.Equipped;
}

public interface IScriptHouseInv : ICheckEquipped;

public interface ICanEquip : ICheckEquipped
{
    void EquipItem(int id);

    void EquipItem(string name) => EquipByName(name);

    private void EquipByName(string name)
    {
        if (TryGetItem(name, out var item))
            EquipItem(item.ID);
    }

    void EquipItems(params int[] ids)
    {
        foreach (var id in ids)
            EquipItem(id);
    }

    void EquipItems(params string[] names)
    {
        foreach (var name in names)
            EquipByName(name);
    }

    void EquipUsableItem(InventoryItem? item);

    void EquipUsableItem(int id)
    {
        if (TryGetItem(id, out var item))
            EquipUsableItem(item);
    }

    void EquipUsableItem(string name)
    {
        if (TryGetItem(name, out var item))
            EquipUsableItem(item);
    }
}

public interface IScriptInventory : ICanEquip
{
    bool HasCategories { get; }
    int MiscSlots { get; }
    int MiscUsedSlots { get; }
    int MiscFreeSlots { get; }

    string GetPool(ItemBase item);
    bool HasSpaceFor(ItemBase item, int quantity = 1);
    bool CanBank(InventoryItem item);
    bool IsFavorited(int itemId);
}
