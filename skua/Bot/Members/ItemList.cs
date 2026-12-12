using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

public sealed class ItemList(IFlashUtil flash, string path)
{
    public List<InventoryItem> All => flash.GetGameObject<List<InventoryItem>>(path, []) ?? [];

    public InventoryItem? Get(string name) => Named(name).FirstOrDefault();

    public InventoryItem? Get(int id) => WithId(id).FirstOrDefault();

    public bool Contains(string name, int quantity) => quantity == 0 || Named(name).Exists(item => Holds(item, quantity));

    public bool Contains(int id, int quantity) => quantity == 0 || WithId(id).Exists(item => Holds(item, quantity));

    internal InventoryItem? Available(string name) => Available(Named(name));

    internal InventoryItem? Available(int id) => Available(WithId(id));

    // Contains accepts any qualifying stack, but quantity and withdrawal use the first match.
    private static InventoryItem? Available(List<InventoryItem> matches) =>
        matches.Exists(item => Holds(item, 1)) ? matches[0] : null;

    internal static bool Holds(ItemBase item, int quantity) => item.Quantity >= quantity || item.Category == ItemCategory.Class;

    private List<InventoryItem> Named(string name) =>
        Find<InventoryItem>(flash, path, "findItemsByName", name).FindAll(item => item.Name == name);

    private List<InventoryItem> WithId(int id) => WithId<InventoryItem>(flash, path, id);

    internal static List<T> WithId<T>(IFlashUtil flash, string path, int id) where T : ItemBase
    {
        var matches = Find<T>(flash, path, "findItemsById", id);
        matches.RemoveAll(item => item.ID != id);
        return matches;
    }

    private static List<T> Find<T>(IFlashUtil flash, string path, string function, object key) where T : ItemBase
    {
        try
        {
            return flash.Call(function, path, key) is { } found ? JsonConvert.DeserializeObject<List<T>>(found) ?? [] : [];
        }
        catch (Exception error) when (error is MiraException or JsonException)
        {
            return [];
        }
    }
}

// The default name lookups ignore case. Flash's findItemsByName would discard valid matches.
internal abstract class AvatarItems<T>(IFlashUtil flash, string path) : ICheckInventory<T> where T : ItemBase
{
    public List<T> Items => flash.GetGameObject<List<T>>(path, []) ?? [];

    public T? GetItem(int id) => WithId(id).FirstOrDefault();

    public bool Contains(int id, int quantity = 1) =>
        quantity == 0 || WithId(id).Exists(item => ItemList.Holds(item, quantity));

    private List<T> WithId(int id)
    {
        try
        {
            return ItemList.WithId<T>(flash, path, id);
        }
        catch (Exception error) when (error is OperationCanceledException or InvalidCastException)
        {
            return [];
        }
    }
}

internal sealed class TempInventory(IFlashUtil flash) : AvatarItems<ItemBase>(flash, "world.myAvatar.tempitems"), IScriptTempInv;
