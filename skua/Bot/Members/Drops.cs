using System.ComponentModel;
using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace Mira.Skua.Bot.Members;

public sealed class Drops(Game game) : IScriptDrop
{
    private readonly HashSet<string> names = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<int> ids = [];
    private readonly HashSet<string> keptNames = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<int> keptIds = [];
    private Request.Patch? restore;
    private JsonNode? configBefore;
    private bool rejectElse;
    private bool rejectAll;

    public event PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public IEnumerable<ItemBase> CurrentDropInfos => Items.Many<ItemBase>(game.Send(Request.DropsItems()));
    public IEnumerable<string> CurrentDrops => CurrentDropInfos.Select(item => item.Name.Trim()).ToList();

    public bool Exists(int id) => Contains(ItemQuery.ItemId(id));
    public bool Exists(string name) => name is not null && name == name.Trim() && Contains(name == "*" ? null : ItemQuery.Name(name));

    private bool Contains(ItemQuery? query) => game.Send(Request.DropsContains(query))?.GetValue<bool>() == true;

    public bool Enabled { get; private set; }
    public int Interval { get; set; } = 1000;
    public IEnumerable<string> ToPickup => names;
    public IEnumerable<int> ToPickupIDs => ids;

    public bool RejectElse
    {
        get => rejectElse;
        set
        {
            rejectElse = value;
            Configure(new() { RejectOthers = rejectElse || rejectAll });
        }
    }

    public void Add(params string[] added)
    {
        names.UnionWith(added.Select(name => name.Trim()));
        game.Send(Request.DropRegistryRegister(added.Select(ItemQuery.Name)));
    }

    public void Add(params int[] added)
    {
        ids.UnionWith(added);
        game.Send(Request.DropRegistryRegister(added.Select(ItemQuery.ItemId)));
    }

    public void Remove(params string[] removed)
    {
        var owned = removed.Where(name => names.Contains(name.Trim()) && !keptNames.Contains(name.Trim())).ToArray();
        if (owned.Length > 0)
            game.Send(Request.DropRegistryUnregister(owned.Select(ItemQuery.Name)));
        names.ExceptWith(removed.Select(name => name.Trim()));
    }

    public void Remove(params int[] removed)
    {
        var owned = removed.Where(id => ids.Contains(id) && !keptIds.Contains(id)).ToArray();
        if (owned.Length > 0)
            game.Send(Request.DropRegistryUnregister(owned.Select(ItemQuery.ItemId)));
        ids.ExceptWith(removed);
    }

    public void Clear() => Clear(game.Calls);

    private void Clear(CancellationToken token)
    {
        ItemQuery[] owned = [
            .. names.Where(name => !keptNames.Contains(name)).Select(ItemQuery.Name),
            .. ids.Where(id => !keptIds.Contains(id)).Select(ItemQuery.ItemId),
        ];
        if (owned.Length > 0)
            game.Send(Request.DropRegistryUnregister(owned), token);
        names.Clear();
        ids.Clear();
    }

    public void Start()
    {
        Enabled = true;
        Configure(new() { Enabled = true });
    }

    public void Stop()
    {
        Enabled = false;
        Configure(new() { Enabled = false });
    }

    internal void Accept(bool ac, bool nonAc)
    {
        Enabled = true;
        Configure(new()
        {
            Enabled = true,
            AcceptAc = ac,
            AcceptAcMemberOnly = ac,
            AcceptNonAc = nonAc,
            AcceptNonAcMemberOnly = nonAc,
        });
    }

    internal void RejectAllDrops(bool value)
    {
        rejectAll = value;
        Enabled = true;
        Configure(new() { Enabled = true, RejectOthers = rejectElse || rejectAll });
    }

    internal void ResetAcceptance() => Configure(new()
    {
        AcceptAc = false,
        AcceptAcMemberOnly = false,
        AcceptNonAc = false,
        AcceptNonAcMemberOnly = false,
    });

    internal void ResetRejection()
    {
        rejectAll = false;
        Configure(new() { RejectOthers = rejectElse });
    }

    private void Configure(Request.Patch.DropRegistryConfigure changes)
    {
        if (configBefore is not null)
            restore = changes.Before(configBefore, restore);
        game.Send(changes);
    }

    internal void Remember()
    {
        foreach (var item in game.Send(Request.DropRegistryRegistered())?.AsArray() ?? [])
        {
            if (item is JsonValue value && value.TryGetValue(out string? name))
                keptNames.Add(name.Trim());
            else if (item?["itemId"] is JsonValue id)
                keptIds.Add(id.GetValue<int>());
        }
        configBefore = game.Send(Request.DropRegistryConfig());
    }

    internal void Restore(CancellationToken token)
    {
        Clear(token);
        if (restore is not null)
            game.Send(restore, token);
    }

    public ValueTask StopAsync()
    {
        Stop();
        return ValueTask.CompletedTask;
    }

    public void Pickup(string name) => game.Send(Request.DropsAccept(ItemQuery.Name(name)));

    public void Pickup(int id) => game.Send(Request.DropsAccept(ItemQuery.ItemId(id)));

    public void Pickup(params string[] picked)
    {
        foreach (var name in picked)
            Pickup(name);
    }

    public void Pickup(params int[] picked)
    {
        foreach (var id in picked)
            Pickup(id);
    }

    public void RejectExcept(params string[] kept) => Reject(item => kept.Contains(item.Name.Trim(), StringComparer.OrdinalIgnoreCase));

    public void RejectExcept(params int[] kept) => Reject(item => kept.Contains(item.ID));

    public void RejectAll(bool skipWait = false) => Reject(_ => false);

    private void Reject(Func<ItemBase, bool> keep)
    {
        foreach (var item in CurrentDropInfos.Where(item => !keep(item)))
            game.Send(Request.DropsReject(ItemQuery.ItemId(item.ID)));
    }

    public void PickupAll(bool skipWait = false)
    {
        foreach (var item in CurrentDropInfos)
            Pickup(item.ID);
    }
}
