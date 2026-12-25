using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

public sealed class Monsters(Game game, IScriptMap map) : IScriptMonster
{
    public List<Monster> MapMonsters => Read(Request.CallbackGetMonsters());
    public List<Monster> CurrentAvailableMonsters => Read(Request.CallbackAvailableMonsters());

    public List<Monster> CurrentMonsters
    {
        get
        {
            try
            {
                var rows = game.Send(Request.SkuaCurrentMonsters())?.GetValue<string>();
                return rows is null ? [] : JsonConvert.DeserializeObject<List<Monster>>(rows) ?? [];
            }
            catch
            {
                return [];
            }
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

    private List<Monster> Read(Request request)
    {
        try
        {
            return game.Send<List<Monster>>(request) ?? [];
        }
        catch
        {
            return [];
        }
    }
}
