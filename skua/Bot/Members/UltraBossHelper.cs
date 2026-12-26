using Skua.Core.Interfaces;
using Skua.Core.Models.Auras;

namespace Mira.Skua.Bot.Members;

public sealed class UltraBossHelper(Game game, Func<IScriptCombat> combat) : IUltraBossHelper
{
    public bool IsCounterAttackEnabled => game.Send(Request.SettingsGet())?["antiCounter"]?.GetValue<bool>() ?? false;
    public bool IsCounterAttackActive => throw Unsupported.Member("UltraBossHelper.IsCounterAttackActive");

    public void EnableCounterAttack() => game.Send(new Request.Patch.SettingsUpdate { AntiCounter = true, Temporary = true });

    public void DisableCounterAttack() => game.Send(new Request.Patch.SettingsUpdate { AntiCounter = false, Temporary = true });

    public void SetAttacksStopped(bool shouldStop) => combat().StopAttacking = shouldStop;

    public (bool hasPositive, bool hasNegative, bool hasReversed) AnalyzeChargeMechanics(
        IScriptSelfAuras auras, string positiveChargeName, string negativeChargeName, string? reversedSuffix = null) =>
        throw Unsupported.Member("UltraBossHelper.AnalyzeChargeMechanics");

    public bool CheckAuraThreshold(IScriptSelfAuras auras, string auraName, int threshold, string comparison = ">=") =>
        throw Unsupported.Member("UltraBossHelper.CheckAuraThreshold");

    public List<Aura> GetAurasMatchingPattern(List<Aura> auras, string namePattern) =>
        throw Unsupported.Member("UltraBossHelper.GetAurasMatchingPattern");

    public bool ShouldUseSkill(IScriptSelfAuras selfAuras, Dictionary<string, Func<float, bool>> conditions) =>
        throw Unsupported.Member("UltraBossHelper.ShouldUseSkill");

    public bool ShouldUseSkill(IScriptTargetAuras targetAuras, Dictionary<string, Func<float, bool>> conditions) =>
        throw Unsupported.Member("UltraBossHelper.ShouldUseSkill");
}
