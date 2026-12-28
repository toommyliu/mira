using Skua.Core.Interfaces;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

internal sealed class Kill(Game game, MiraBot bot, Combat combat) : Farming(game, bot), IScriptKill
{
    public void Player(string name)
    {
        combat.AttackPlayer(name);
        Bot.Wait.ForMonsterDeath();
    }

    public void Monster(Monster monster) => Monster(monster, null);
    public void Monster(Monster monster, CancellationToken? token) => Run(token, run => ById(monster.MapID, MonsterIdKind.Spawn, run));
    public void Monster(int id) => Monster(id, null);
    public void Monster(string name) => Monster(name, null);
    public void Monster(int id, CancellationToken? token) => Run(token, run => ById(id, MonsterIdKind.SpawnOrSpecies, run));
    public void Monster(string name, CancellationToken? token) => Run(token, run => ByName(name, run));

    internal static bool Matches(Monster monster, string name) =>
        name == "*" || string.Equals(name.Trim(), monster.Name.Trim(), StringComparison.OrdinalIgnoreCase);

    private void ByName(string name, CombatRun run)
    {
        run.WaitWhilePlaying(Bot, () => Available.Exists(m => m.Alive && Matches(m, name)), SpawnRetries);
        Attack(MonsterQuery.Name(name), run);
    }

    internal void ById(int id, MonsterIdKind kind, CombatRun run)
    {
        Monster? target = null;
        run.WaitWhilePlaying(Bot, () => (target = Combat.Select(Available, id, kind)) is not null, SpawnRetries);
        if (run.Continue() && (target ?? Combat.Select(Available, id, kind)) is { } found)
            Attack(found, run);
    }

    private int SpawnRetries => Bot.Wait.OverrideTimeout ? Bot.Wait.MonsterActionTimeout : 10;

    internal bool Attack(Monster target, CombatRun run) => Attack(MonsterQuery.MonMapId(target.MapID), run);

    private bool Attack(MonsterQuery query, CombatRun run)
    {
        if (!run.Continue())
            return false;

        var release = run.ReleaseWith;
        try
        {
            if (!combat.Attack(query, run.Token))
            {
                release = null;
                return false;
            }
            if (release is null)
            {
                MiraBot.Sleep(Bot.Options.ActionDelay, run.Token);
                Bot.Wait.ForMonsterDeath();
            }
            else if (run.Delay(Bot.Options.ActionDelay))
                run.WaitWhilePlaying(Bot, () => !Bot.Player.HasTarget);
            return true;
        }
        finally
        {
            if (release is { IsCancellationRequested: false } cleanup)
            {
                try
                {
                    combat.CancelAutoAttack(cleanup);
                }
                finally
                {
                    combat.CancelTarget(cleanup);
                }
            }
        }
    }

    protected override bool StayInCell => true;

    protected override void Farm(string[] names, CombatRun run)
    {
        while (run.Continue())
        {
            if (names is ["*"])
            {
                var targets = Available;
                if (targets.Count == 0)
                    run.Delay(Math.Max(1, Bot.Wait.WAIT_SLEEP));
                foreach (var target in targets)
                {
                    if (!run.Continue())
                        return;
                    Attack(target, run);
                    if (!run.Delay(Bot.Options.ActionDelay))
                        return;
                }
            }
            else
            {
                foreach (var name in names)
                {
                    ByName(name, run);
                    if (!run.Delay(Bot.Options.ActionDelay))
                        return;
                }
            }
        }
    }
}
