using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

public sealed class ItemList<T>(IFlashUtil flash, string path) where T : ItemBase
{
    public List<T> All => flash.GetGameObject<List<T>>(path, []) ?? [];

    public T? Get(string name) => Named(name).FirstOrDefault();
    public T? Get(int id) => WithId(id).FirstOrDefault();

    public int Quantity(string name) => Named(name, countsOnly: true).FirstOrDefault()?.Quantity ?? 0;
    public int Quantity(int id) => WithId(id, countsOnly: true).FirstOrDefault()?.Quantity ?? 0;

    public bool Contains(string name, int quantity) => quantity == 0 || Named(name, countsOnly: true).Any(item => Holds(item, quantity));
    public bool Contains(int id, int quantity) => quantity == 0 || WithId(id, countsOnly: true).Any(item => Holds(item, quantity));

    private static bool Holds(T item, int quantity) => item.Quantity >= quantity || item.Category == ItemCategory.Class;

    private IEnumerable<T> Named(string name, bool countsOnly = false) =>
        Find("findItemsByName", name, countsOnly).Where(item => item.Name == name);

    private IEnumerable<T> WithId(int id, bool countsOnly = false) =>
        Find("findItemsById", id, countsOnly).Where(item => item.ID == id);

    private List<T> Find(string function, object key, bool countsOnly)
    {
        try
        {
            return flash.Call(function, path, key, countsOnly) is { } found ? JsonConvert.DeserializeObject<List<T>>(found) ?? [] : [];
        }
        catch (Exception error) when (error is MiraException or JsonException)
        {
            return [];
        }
    }
}
