using Skua.Core.Interfaces;
using Skua.Core.Models;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

internal sealed class Hunt(Game game, MiraBot bot, Kill kill) : Farming(game, bot), IScriptHunt
{
    private long? lastJump;

    public void Monster(int id) => Monster(id, null);
    public void Monster(int id, CancellationToken? token) =>
        Run(token, run => Search(run, [], id, HuntPriorities.None, checkMapId: true));

    public void Monster(string name) => Monster(name, null);
    public void Monster(string name, CancellationToken? token) => WithPriority(name, HuntPriorities.None, token);
    public void Monster(Monster monster) => Monster(monster, null);
    public void Monster(Monster monster, CancellationToken? token) => Run(token, run => BySpawn(monster.MapID, run));

    public void WithPriority(Monster monster, HuntPriorities priority) => Monster(monster);
    public void WithPriority(Monster monster, HuntPriorities priority, CancellationToken? token) => Monster(monster, token);
    public void WithPriority(int id, HuntPriorities priority) => WithPriority(id, priority, null);
    public void WithPriority(int id, HuntPriorities priority, CancellationToken? token) =>
        Run(token, run => Search(run, [], id, priority));
    public void WithPriority(string name, HuntPriorities priority) => WithPriority(name, priority, null);
    public void WithPriority(string name, HuntPriorities priority, CancellationToken? token) =>
        Run(token, run => Search(run, name.Split('|'), null, priority));

    protected override bool StayInCell => false;
    protected override void Farm(string[] names, CombatRun run) => Search(run, names, null, HuntPriorities.None);

    private void BySpawn(int spawn, CombatRun run)
    {
        Game.Send(Request.CombatHunt(MonsterQuery.MonMapId(spawn)), run.Token);
        kill.ById(spawn, MonsterIdKind.Spawn, run);
    }

    private void Search(CombatRun run, string[] names, int? id, HuntPriorities priority, bool checkMapId = false)
    {
        while (run.Continue())
        {
            var map = Game.Send<List<Monster>>(Request.CallbackGetMonsters()) ?? [];
            if (!run.Continue())
                return;
            if (checkMapId && id is int spawn && map.Exists(m => m.MapID == spawn))
            {
                BySpawn(spawn, run);
                return;
            }
            checkMapId = false;
            var attacked = priority == HuntPriorities.None
                ? VisitCells(map, names, id, run)
                : Prioritize(map, names, id, priority, run);
            if (attacked && !run.Farming)
                return;
            if (!attacked && !run.Delay(200))
                return;
        }
    }

    private bool VisitCells(List<Monster> map, string[] names, int? id, CombatRun run)
    {
        var cells = Cells(map, names, id, run.Farming);
        if (cells.Count == 0)
            return false;
        var here = Bot.Player.Cell;
        var local = cells.FindIndex(cell => SameCell(cell, here));
        if (local > 0)
        {
            cells.RemoveAt(local);
            cells.Insert(0, here);
        }

        var attacked = false;
        foreach (var cell in cells)
        {
            if (!run.Continue())
                break;
            if (!Move(here, cell, run))
                continue;
            here = cell;
            if (TryCell(names, id, run))
            {
                attacked = true;
                if (!run.Farming)
                    break;
            }
        }
        return attacked;
    }

    private static List<string> Cells(List<Monster> map, string[] names, int? id, bool farm)
    {
        var alive = map.Where(m => m.Alive);
        if (id.HasValue)
            return alive.Where(m => m.ID == id).Select(m => m.Cell).Distinct().ToList();

        var cells = names.SelectMany(name => alive.Where(m => Kill.Matches(m, name)))
            .Select(m => m.Cell).Distinct().ToList();
        if (farm)
            cells.Reverse();
        return cells;
    }

    private bool TryCell(string[] names, int? id, CombatRun run)
    {
        var available = Available;
        if (id.HasValue)
            return Combat.Select(available, id.Value, MonsterIdKind.Species) is { } target && kill.Attack(target, run);
        foreach (var name in names)
            if (available.Find(m => m.Alive && Kill.Matches(m, name)) is { } match && kill.Attack(match, run))
                return true;
        return false;
    }

    private bool Prioritize(List<Monster> map, string[] names, int? id, HuntPriorities priority, CombatRun run)
    {
        var candidates = map.Where(m => m.Alive && (id.HasValue ? m.ID == id : names.Any(n => Kill.Matches(m, n))));
        string? here = null;
        List<Monster>? available = null;
        HashSet<string>? blocked = null;
        int Health(Monster m) => priority.HasFlag(HuntPriorities.HighHP) ? -m.HP : priority.HasFlag(HuntPriorities.LowHP) ? m.HP : 0;
        bool Remote(Monster m) => priority.HasFlag(HuntPriorities.Close) && !SameCell(here ??= Bot.Player.Cell, m.Cell);
        foreach (var target in candidates.OrderBy(Remote).ThenBy(Health))
        {
            if (!run.Continue())
                return false;
            if (blocked?.Contains(target.Cell) == true)
                continue;
            if (!SameCell(here ??= Bot.Player.Cell, target.Cell))
            {
                available = null;
                if (!Move(here, target.Cell, run))
                {
                    (blocked ??= new(StringComparer.OrdinalIgnoreCase)).Add(target.Cell);
                    continue;
                }
                here = target.Cell;
            }
            available ??= Available;
            if (available.Exists(m => m.MapID == target.MapID && m.Alive) && kill.Attack(target, run))
                return true;
        }
        return false;
    }

    private static bool SameCell(string a, string b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);

    private bool Move(string here, string cell, CombatRun run)
    {
        if (SameCell(here, cell))
            return run.Continue();
        var delay = lastJump is long last ? Bot.Options.HuntDelay - (Environment.TickCount64 - last) : 0;
        if (!run.Delay((int)Math.Max(0, delay)))
            return false;
        var moved = Game.Send(Request.SkuaJump(cell, "Left", autoCorrect: true, clientOnly: false), run.Token);
        if (!run.Delay(Bot.Options.ActionDelay))
            return false;
        lastJump = Environment.TickCount64;
        return moved?.GetValue<bool>() == true && run.Continue();
    }
}
