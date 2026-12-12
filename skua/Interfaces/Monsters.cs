using Skua.Core.Models.Monsters;

namespace Skua.Core.Interfaces;

public interface IScriptMonster
{
    List<Monster> CurrentAvailableMonsters { get; }
    List<Monster> CurrentMonsters { get; }
    List<Monster> MapMonsters { get; }
    Dictionary<string, List<Monster>> GetCellMonsters();

    bool Exists(int id) => CurrentAvailableMonsters.Any(monster => monster.ID == id || monster.MapID == id);
    bool Exists(string name) => CurrentAvailableMonsters.Any(monster => name == "*" || Named(monster, name));

    bool TryGetMonster(int id, out Monster? monster)
    {
        monster = MapMonsters.Find(candidate => candidate.ID == id);
        return monster is not null;
    }

    bool TryGetMonster(string name, out Monster? monster)
    {
        monster = MapMonsters.Find(candidate => name == "*" || Named(candidate, name));
        return monster is not null;
    }

    List<Monster> GetMonstersByCell(string cell) =>
        MapMonsters.FindAll(monster => string.Equals(monster.Cell, cell, StringComparison.OrdinalIgnoreCase));

    List<string> GetMonsterCells(int id) => Cells(monster => monster.ID == id);
    List<string> GetMonsterCells(string name) => Cells(monster => Named(monster, name));

    List<string> GetLivingMonsterCells(int id) => LivingCells(id);
    List<string> GetLivingMonsterCells(string name) =>
        Cells(monster => monster.Alive && (name == "*" || Named(monster, name)));

    List<string> GetLivingMonsterDataLeafCells(int id) => LivingCells(id);

    List<string> GetLivingMonsterDataLeafCells(string name)
    {
        if (name == "*")
            return MapMonsters.Where(monster => monster.Alive).Select(monster => monster.Cell).Distinct().ToList();

        if (!TryGetMonster(name, out var match) || match is null)
            return [];

        return Cells(monster => monster.Alive && monster.ID == match.ID);
    }

    private static bool Named(Monster monster, string name) =>
        string.Equals(monster.Name.Trim(), name.Trim(), StringComparison.OrdinalIgnoreCase);

    private List<string> LivingCells(int id) => Cells(monster => monster.Alive && monster.ID == id);

    private List<string> Cells(Func<Monster, bool> include)
    {
        try
        {
            return MapMonsters.Where(include).Select(monster => monster.Cell).Distinct().ToList();
        }
        catch
        {
            return [];
        }
    }
}
