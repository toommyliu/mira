using Skua.Core.Models.Auras;

namespace Skua.Core.Interfaces;

public interface IScriptAuras
{
    List<Aura> Auras { get; }
    Aura? GetAura(string auraName);
    float GetAuraValue(string auraName);
    bool HasActiveAura(string auraName);
    bool HasAnyActiveAura(params string[] auraNames);

    bool TryGetAura(string auraName, out Aura? aura)
    {
        var active = HasActiveAura(auraName);
        aura = active ? GetAura(auraName) : null;
        return active;
    }

    List<AuraSnapshot> Snapshots { get; }
    AuraSnapshot? GetAuraSnapshot(string auraName);
    int GetAuraStacks(string auraName);
    float GetAuraRuleStacks(string auraName);
}

public interface IScriptSelfAuras : IScriptAuras
{
    string GetPlayerAura(string playerName);
}

public interface IScriptTargetAuras : IScriptAuras
{
    string GetMonsterAura(int monID);
    string GetMonsterAura(string monsterName);
}

public interface IUltraBossHelper
{
    bool IsCounterAttackEnabled { get; }
    bool IsCounterAttackActive { get; }
    void EnableCounterAttack();
    void DisableCounterAttack();
    void SetAttacksStopped(bool shouldStop);

    bool ShouldUseSkill(IScriptSelfAuras selfAuras, Dictionary<string, Func<float, bool>> conditions);
    bool ShouldUseSkill(IScriptTargetAuras targetAuras, Dictionary<string, Func<float, bool>> conditions);
    List<Aura> GetAurasMatchingPattern(List<Aura> auras, string namePattern);
    bool CheckAuraThreshold(IScriptSelfAuras auras, string auraName, int threshold, string comparison = ">=");
    (bool hasPositive, bool hasNegative, bool hasReversed) AnalyzeChargeMechanics(
        IScriptSelfAuras auras, string positiveChargeName, string negativeChargeName, string? reversedSuffix = null);
}
