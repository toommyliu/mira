using Skua.Core.Models.Items;

namespace Skua.Core.Interfaces;

public interface ICanBank : ICheckInventory<InventoryItem>, ILimitedInventory
{
    bool ToBank(InventoryItem item);
    bool ToBank(int id) => TryGetItem(id, out var item) && ToBank(item);
    bool ToBank(string name) => TryGetItem(name, out var item) && ToBank(item);

    void ToBank(params int[] ids)
    {
        foreach (var id in ids)
            ToBank(id);
    }

    void ToBank(params string[] names)
    {
        foreach (var name in names)
            ToBank(name);
    }

    bool EnsureToBank(int id);
    bool EnsureToBank(string name);

    void EnsureToBank(params int[] ids)
    {
        foreach (var id in ids)
            EnsureToBank(id);
    }

    void EnsureToBank(params string[] names)
    {
        foreach (var name in names)
            EnsureToBank(name);
    }

    void BankAllCoinItems() => DepositCoins(static _ => true);

    void BankAllCoinItems(params int[] excludeIds) =>
        DepositCoins(item => excludeIds?.Contains(item.ID) != true);

    void BankAllCoinItems(params string[] excludeNames) =>
        DepositCoins(item => excludeNames?.Contains(item.Name, StringComparer.Ordinal) != true);

    void BankAllCoinItems(ItemCategory[] filterOut) =>
        DepositCoins(item => filterOut?.Contains(item.Category) != true);

    void BankAllCoinItems(Predicate<InventoryItem> predicate) => DepositCoins(predicate);

    private void DepositCoins(Predicate<InventoryItem> include)
    {
        foreach (var item in Items)
            if (item is { Coins: true, Equipped: false } &&
                !string.Equals(item.Name, "Treasure Potion", StringComparison.OrdinalIgnoreCase) &&
                include(item))
                ToBank(item);
    }
}

public interface IScriptBank : ICheckInventory<InventoryItem>, ILimitedInventory
{
    bool Loaded { get; set; }
    void Open();
    void Load(bool waitForLoad = true);

    bool Swap(InventoryItem invItem, InventoryItem bankItem);
    bool Swap(int invItem, int bankItem);
    bool Swap(string invItem, string bankItem);
    bool EnsureSwap(int invItem, int bankItem, bool loadBank = true);
    bool EnsureSwap(string invItem, string bankItem, bool loadBank = true);

    bool ToInventory(InventoryItem item);
    bool ToInventory(int id) => TryGetItem(id, out var item) && RequestWithdrawal(item);
    bool ToInventory(string name) => TryGetItem(name, out var item) && RequestWithdrawal(item);

    private bool RequestWithdrawal(InventoryItem item)
    {
        // Skua's name and ID overloads report false even when the transfer succeeds.
        _ = ToInventory(item);
        return false;
    }

    void ToInventory(params int[] ids)
    {
        foreach (var id in ids)
            ToInventory(id);
    }

    void ToInventory(params string[] names)
    {
        foreach (var name in names)
            ToInventory(name);
    }

    bool EnsureToInventory(int id, bool loadBank = true);
    bool EnsureToInventory(string name, bool loadBank = true);

    void EnsureToInventory(bool loadBank, params int[] ids)
    {
        if (loadBank)
            Load();
        foreach (var id in ids)
            EnsureToInventory(id, loadBank: false);
    }

    void EnsureToInventory(bool loadBank, params string[] names)
    {
        if (loadBank)
            Load();
        foreach (var name in names)
            EnsureToInventory(name, loadBank: false);
    }
}
