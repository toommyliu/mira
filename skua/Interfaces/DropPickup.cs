using System.ComponentModel;
using Skua.Core.Models.Items;

namespace Skua.Core.Interfaces;

public interface IScriptDrop : INotifyPropertyChanged
{
    IEnumerable<ItemBase> CurrentDropInfos { get; }
    IEnumerable<string> CurrentDrops { get; }
    bool Exists(int id) => CurrentDropInfos?.Any(item => item?.ID == id) == true;
    bool Exists(string name) => name == "*" ? CurrentDrops.Any() : CurrentDrops.Contains(name, StringComparer.OrdinalIgnoreCase);

    void Pickup(int id);
    void Pickup(string name);
    void Pickup(params int[] ids);
    void Pickup(params string[] names);
    void PickupAll(bool skipWait = false);
    void PickupACItems() => Pickup(CurrentDropInfos.Where(item => item.Coins).Select(item => item.Name).ToArray());

    void PickupFast(params int[] ids)
    {
        foreach (var id in ids)
            Pickup(id);
    }

    void PickupFast(params string[] names)
    {
        foreach (var name in names)
            Pickup(name);
    }

    void RejectAll(bool skipWait = false);
    void RejectExcept(params int[] ids);
    void RejectExcept(params string[] names);

    IEnumerable<int> ToPickupIDs { get; }
    IEnumerable<string> ToPickup { get; }
    void Add(params int[] ids);
    void Add(params string[] names);
    void Remove(params int[] ids);
    void Remove(params string[] names);
    void Clear();

    bool Enabled { get; }
    bool RejectElse { get; set; }
    int Interval { get; set; }
    void Start();
    void Stop();
    ValueTask StopAsync();
}
