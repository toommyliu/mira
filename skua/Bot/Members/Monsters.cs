using Skua.Core.Interfaces;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

public sealed class Monsters(IFlashUtil flash, IScriptMap map, IScriptPlayer player) : IScriptMonster
{
    public List<Monster> MapMonsters => Read("getMonsters");
    public List<Monster> CurrentAvailableMonsters => Read("availableMonsters");

    public List<Monster> CurrentMonsters
    {
        get
        {
            string? cell = null;
            return MapMonsters.FindAll(monster =>
                string.Equals(monster.Cell, cell ??= player.Cell, StringComparison.OrdinalIgnoreCase));
        }
    }

    public Dictionary<string, List<Monster>> GetCellMonsters()
    {
        var labels = map.Cells;
        if (labels is not { Count: > 0 })
            return [];

        var byCell = MapMonsters.ToLookup(monster => monster.Cell, StringComparer.OrdinalIgnoreCase);
        var result = new Dictionary<string, List<Monster>>(labels.Count);
        var assigned = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var label in labels)
        {
            if (result.ContainsKey(label))
                continue;
            var matches = byCell[label];
            // Scripts can mutate a monster in one spelling of the cell independently of another.
            result.Add(label, assigned.Add(label) ? [.. matches] : [.. matches.Select(Copy)]);
        }
        return result;
    }

    private static Monster Copy(Monster monster) => new()
    {
        ID = monster.ID,
        MapID = monster.MapID,
        Name = monster.Name,
        Race = monster.Race,
        Cell = monster.Cell,
        HP = monster.HP,
        MaxHP = monster.MaxHP,
        State = monster.State,
        FileName = monster.FileName,
    };

    private List<Monster> Read(string function)
    {
        try
        {
            return flash.Call<List<Monster>>(function) ?? [];
        }
        catch
        {
            return [];
        }
    }
}
