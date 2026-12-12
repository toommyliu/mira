namespace Skua.Core.Models.Skills;

public enum ClassUseMode
{
    Base,
    Atk,
    Def,
    Farm,
    Solo,
    Supp,
    Dodge,
    Ultra,
}

public static class ClassUseModeExtensions
{
    public static string[] ToArray() => Enum.GetNames<ClassUseMode>();
}

public enum SkillUseMode
{
    UseIfAvailable,
    WaitForCooldown,
}

public class AdvancedSkill
{
    public const int TickMs = 100;
    private const string Available = "Use if Available";

    public AdvancedSkill()
        : this("Generic", "0 | 1 | 2 | 3 | 4", 250, ClassUseMode.Base, SkillUseMode.UseIfAvailable)
    {
    }

    public AdvancedSkill(string className, string skills, int skillTimeout = -1, string classUseMode = "Base",
        string skillUseMode = "UseIfAvailable", bool resetComboOnTargetChange = false)
        : this(className, skills, skillTimeout, Enum.Parse<ClassUseMode>(classUseMode, ignoreCase: true),
            Enum.Parse<SkillUseMode>(skillUseMode, ignoreCase: true), resetComboOnTargetChange)
    {
    }

    public AdvancedSkill(string className, string skills, int skillTimeout = -1, int classUseMode = 0,
        SkillUseMode skillUseMode = SkillUseMode.UseIfAvailable, bool resetComboOnTargetChange = false)
        : this(className, skills, skillTimeout, (ClassUseMode)classUseMode, skillUseMode, resetComboOnTargetChange)
    {
    }

    public AdvancedSkill(string className, string skills, int skillTimeout, ClassUseMode classUseMode,
        SkillUseMode skillUseMode, bool resetComboOnTargetChange = false)
    {
        ClassName = className;
        Skills = skills;
        SkillTimeout = skillTimeout;
        ClassUseMode = classUseMode;
        SkillUseMode = skillUseMode;
        ResetComboOnTargetChange = resetComboOnTargetChange;
    }

    public AdvancedSkill(string className, string skills, int skillTimeout, string classUseMode,
        SkillUseMode skillUseMode, bool resetComboOnTargetChange = false)
        : this(className, skills, skillTimeout, Enum.Parse<ClassUseMode>(classUseMode, ignoreCase: true),
            skillUseMode, resetComboOnTargetChange)
    {
    }

    public string ClassName { get; set; }
    public string Skills { get; set; }
    public int SkillTimeoutMs { get; set; }

    public int SkillTimeout
    {
        get => SkillTimeoutMs <= 0 ? SkillTimeoutMs : 1 + (SkillTimeoutMs - 1) / TickMs;
        set => SkillTimeoutMs = value <= 0 ? value : (int)Math.Min((long)value * TickMs, int.MaxValue);
    }

    public ClassUseMode ClassUseMode { get; set; }
    public SkillUseMode SkillUseMode { get; set; }
    public bool ResetComboOnTargetChange { get; set; }

    private bool UseIfAvailable => SkillUseMode == SkillUseMode.UseIfAvailable;

    public string SaveString =>
        $"{ClassUseMode} = {ClassName} = {Skills} = {(UseIfAvailable ? Available : SkillTimeout.ToString())}";

    public override string ToString()
    {
        var mode = UseIfAvailable ? Available : "Wait for Cooldown";
        var reset = ResetComboOnTargetChange ? " [Reset on Target Change]" : "";
        return $"{ClassUseMode} : {ClassName} = {Skills} [{mode}]{reset}";
    }

    public override bool Equals(object? obj) =>
        obj is AdvancedSkill other && ClassUseMode == other.ClassUseMode &&
        string.Equals(ClassName, other.ClassName, StringComparison.OrdinalIgnoreCase);

    public override int GetHashCode()
    {
        var hash = new HashCode();
        hash.Add(ClassName, StringComparer.OrdinalIgnoreCase);
        hash.Add(ClassUseMode);
        return hash.ToHashCode();
    }
}

public static class SkillRuleText
{
    public static bool HasOr(string rules)
    {
        var quoted = false;
        for (var i = 0; i < rules.Length; i++)
        {
            if (rules[i] == '"' && (!quoted || rules[i - 1] != '\\'))
                quoted = !quoted;

            if (!quoted && (i == 0 || char.IsWhiteSpace(rules[i - 1])) &&
                rules.AsSpan(i).StartsWith("OR", StringComparison.OrdinalIgnoreCase) &&
                (i + 2 == rules.Length || char.IsWhiteSpace(rules[i + 2])))
                return true;
        }
        return false;
    }
}
