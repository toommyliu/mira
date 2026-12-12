using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Monsters;
using Skua.Core.Scripts;

namespace Mira.Skua.Bot.Members;

public sealed class Monsters(IFlashUtil flash, IScriptMap map, IScriptPlayer player)
    : ScriptMonster(new(() => flash), new(() => map), new(() => player)), IScriptMonster
{
    public new List<Monster> CurrentMonsters
    {
        get
        {
            try
            {
                return flash.Call("getMonsters", true) is { } rows ? JsonConvert.DeserializeObject<List<Monster>>(rows) ?? [] : [];
            }
            catch (Exception error) when (error is MiraException or JsonException)
            {
                return [];
            }
        }
    }

    public new Dictionary<string, List<Monster>> GetCellMonsters()
    {
        var cells = map.Cells;
        if (cells is null || cells.Count == 0)
            return [];

        var byCell = MapMonsters.ToLookup(monster => monster.Cell);
        var result = new Dictionary<string, List<Monster>>();
        foreach (var cell in cells)
            result[cell] = byCell[cell].ToList();
        return result;
    }
}
