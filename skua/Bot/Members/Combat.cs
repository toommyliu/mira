using Skua.Core.Interfaces;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

internal enum MonsterIdKind { Spawn, Species, SpawnOrSpecies }

public sealed class Combat(Game game, Paths paths, Func<IScriptMonster> monsters) : IScriptCombat
{
    private readonly object attackGate = new();
    private volatile TaskCompletionSource? attackPause;

    public bool EnableCounterHandler
    {
        get => game.Counters.Enabled;
        set => game.Counters.Enabled = value;
    }

    public bool StopAttacking
    {
        get => attackPause is not null || game.Counters.Pause is not null;
        set
        {
            if (!value)
            {
                ResumeAttacks();
                return;
            }
            lock (attackGate)
                attackPause ??= new(TaskCreationOptions.RunContinuationsAsynchronously);
        }
    }

    internal Task? AttackPause => attackPause?.Task;

    internal void ResumeAttacks(Task? expected = null)
    {
        lock (attackGate)
        {
            if (attackPause is not { } pause || (expected is not null && pause.Task != expected))
                return;
            attackPause = null;
            pause.SetResult();
        }
    }

    public void ApproachTarget() => paths.Call("world.approachTarget");

    internal static Monster? Select(List<Monster> available, int id, MonsterIdKind kind)
    {
        if (kind != MonsterIdKind.Species)
        {
            var spawn = available.Find(m => m.MapID == id);
            if (spawn is not null || kind == MonsterIdKind.Spawn)
                return spawn is { Alive: true } ? spawn : null;
        }
        return available.Where(m => m.ID == id && m.Alive).MinBy(m => (m.HP, m.MapID));
    }

    public bool Attack(int id) => Attack(id, MonsterIdKind.SpawnOrSpecies);

    public bool Attack(Monster monster) => Attack(monster.MapID, MonsterIdKind.Spawn);

    private bool Attack(int id, MonsterIdKind kind) =>
        CanAttack(game.Calls) && Select(monsters().CurrentAvailableMonsters, id, kind) is { } target
            && Attack(MonsterQuery.MonMapId(target.MapID), game.Calls);

    public bool Attack(string name) => Attack(MonsterQuery.Name(name), game.Calls);

    internal bool Attack(MonsterQuery query, CancellationToken token) =>
        CanAttack(token) && game.Send(Request.CombatAttack(query), token)?.GetValue<bool>() == true;

    private bool CanAttack(CancellationToken token)
    {
        if (game.Counters.Pause is not null)
            return false;
        if (attackPause is null)
            return true;
        CancelTarget(token);
        return false;
    }

    public bool AttackPlayer(string name) => game.Send<bool>(Request.CallbackAttackPlayer(name));

    public void CancelAutoAttack() => CancelAutoAttack(game.Calls);

    internal void CancelAutoAttack(CancellationToken token) => game.Send(Request.CombatCancelAutoAttack(), token);

    public void CancelTarget() => CancelTarget(game.Calls);

    internal void CancelTarget(CancellationToken token) => game.Send(Request.CombatCancelTarget(), token);

    public void Exit() => game.Send(Request.CombatExit());

    public void UntargetSelf() => game.Send(Request.CallbackUntargetSelf());
}
