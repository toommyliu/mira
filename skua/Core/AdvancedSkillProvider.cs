using Skua.Core.Interfaces;
using Skua.Core.Models.Players;
using static Skua.Core.Skills.RotationStep;

namespace Skua.Core.Skills;

public class AdvancedSkillProvider(IScriptPlayer player, IScriptSelfAuras self, IScriptTargetAuras target,
    IScriptCombat combat, IFlashUtil flash) : ISkillProvider
{
    private readonly record struct TargetKey(int MapId, int Id, string Cell, string Name);

    [ThreadStatic] internal static (CancellationToken Stopping, ManualResetEventSlim? Resumed) Worker;
    internal IScriptCombat Combat => combat;

    private RotationStep[] steps = [];
    private TargetKey? lastTarget;
    private int next;

    public int SkillCount => steps.Length;
    public bool ResetOnTarget { get; set; }

    public void Load(string skills)
    {
        List<RotationStep> parsed = [];
        foreach (var step in skills.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            if (!char.IsAsciiDigit(step[0]))
                continue;
            if (steps.Length > 0)
                throw new ArgumentException("The provider already has a rotation.", nameof(skills));
            try
            {
                parsed.Add(RotationStep.Parse(step));
            }
            catch (OverflowException)
            {
                steps = [.. parsed, new RotationStep(step[0] - '0', false, false, [])];
                throw;
            }
        }
        if (parsed.Count > 0)
            steps = parsed.ToArray();
    }

    public void Save(string file) { }

    public (int, int) GetNextSkill()
    {
        if (steps.Length == 0)
            return (-1, -1);
        var index = next;
        next = index + 1 == steps.Length ? 0 : index + 1;
        return (index, steps[index].Skill);
    }

    public bool OnTargetReset()
    {
        if (!ResetOnTarget)
            return false;

        var previous = lastTarget;
        lastTarget = player.HasTarget && player.Target is { } monster
            ? new TargetKey(monster.MapID, monster.ID, monster.Cell, monster.Name)
            : null;
        if (previous is null || previous == lastTarget)
            return false;
        next = 0;
        return true;
    }

    public void OnPlayerDeath()
    {
        lastTarget = null;
        next = 0;
    }

    public void Stop()
    {
        CancelAttacks(CancellationToken.None);
        OnPlayerDeath();
    }

    internal void CancelAttacks(CancellationToken cancel)
    {
        cancel.ThrowIfCancellationRequested();
        combat.CancelAutoAttack();
        cancel.ThrowIfCancellationRequested();
        combat.CancelTarget();
    }

    public bool? ShouldUseSkill(int skillIndex, bool canUse)
    {
        if ((uint)skillIndex >= (uint)steps.Length)
            return true;
        var step = steps[skillIndex];
        if (!canUse && step.Skip)
            return null;

        bool? matched = null;
        foreach (var rule in step.Rules)
        {
            Worker.Resumed?.Wait(Worker.Stopping);
            if (!player.Alive)
                return false;
            if (rule is Wait wait)
            {
                if (Worker.Stopping.WaitHandle.WaitOne(wait.Milliseconds))
                    return false;
                continue;
            }

            if (matched == true && step.Any)
                continue;
            matched = rule switch
            {
                Threshold limit => CheckStat(limit),
                AuraGroup group => CheckAuras(group),
                _ => throw new InvalidOperationException(),
            };
            if (matched == false && !step.Any)
                break;
        }
        if (matched != false)
            return true;
        return step.Skip ? null : false;
    }

    private bool CheckStat(Threshold limit)
    {
        switch (limit.Stat)
        {
            case Stat.Health:
                var hp = player.Health;
                return hp != 0 && limit.Matches(hp, limit.Percent ? player.MaxHealth : 0);
            case Stat.Mana:
                var max = limit.Percent ? player.MaxMana : 0;
                return (!limit.Percent || max != 0) && limit.Matches(player.Mana, max);
            case Stat.PartyHealth:
                var players = flash.GetGameObject<Dictionary<string, PlayerInfo>>("world.uoTree");
                if (players is not { Count: > 0 })
                    return false;
                var cell = player.Cell;
                if (string.IsNullOrEmpty(cell))
                    return false;
                foreach (var member in players.Values)
                {
                    if (member is { HP: > 0 } && string.Equals(member.Cell, cell, StringComparison.OrdinalIgnoreCase)
                        && limit.Matches(member.HP, member.MaxHP))
                        return true;
                }
                return false;
            default:
                throw new InvalidOperationException();
        }
    }

    private bool CheckAuras(AuraGroup group)
    {
        foreach (var aura in group.Checks)
        {
            var stacks = aura.Target
                ? player.HasTarget ? target.GetAuraRuleStacks(aura.Name) : 0
                : self.GetAuraRuleStacks(aura.Name);
            var matches = aura.Greater ? stacks >= aura.Stacks : stacks <= aura.Stacks;
            if (matches == group.Any)
                return matches;
        }
        return !group.Any;
    }
}
