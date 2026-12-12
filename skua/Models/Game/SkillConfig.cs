using System.Text.Json.Serialization;
using static System.Text.Json.Serialization.JsonIgnoreCondition;

namespace Skua.Core.Models.Skills;

public class AdvancedSkillsConfigJson : Dictionary<string, Dictionary<string, SkillModeJson>>;

public class SkillModeJson
{
    [JsonPropertyName("skillUseMode")] public string SkillUseMode { get; set; } = "UseIfAvailable";
    [JsonPropertyName("skillTimeout")] public int SkillTimeout { get; set; } = 100;

    [JsonPropertyName("skillTimeoutMs"), JsonIgnore(Condition = WhenWritingNull)]
    public int? SkillTimeoutMs { get; set; }

    [JsonPropertyName("resetComboOnTargetChange"), JsonIgnore(Condition = WhenWritingDefault)]
    public bool ResetComboOnTargetChange { get; set; }

    [JsonPropertyName("skills")] public List<AdvancedSkillJson> Skills { get; set; } = [];
}

public class AdvancedSkillJson
{
    [JsonPropertyName("skillId")] public int SkillId { get; set; }

    [JsonPropertyName("rules"), JsonIgnore(Condition = WhenWritingNull)]
    public List<SkillRuleJson>? Rules { get; set; }

    [JsonPropertyName("skipOnMatch"), JsonIgnore(Condition = WhenWritingDefault)]
    public bool SkipOnMatch { get; set; }

    [JsonPropertyName("isMultiAura"), JsonIgnore(Condition = WhenWritingDefault)]
    public bool MultiAura { get; set; }

    [JsonPropertyName("multiAuraOperator"), JsonIgnore(Condition = WhenWritingNull)]
    public string? MultiAuraOperator { get; set; }

    [JsonPropertyName("ruleOperator"), JsonIgnore(Condition = WhenWritingNull)]
    public string? RuleOperator { get; set; }
}

public class SkillRuleJson
{
    [JsonPropertyName("type")] public string Type { get; set; } = "None";

    [JsonPropertyName("value"), JsonIgnore(Condition = WhenWritingNull)]
    public float? Value { get; set; }

    [JsonPropertyName("comparison"), JsonIgnore(Condition = WhenWritingNull)]
    public string? Comparison { get; set; }

    [JsonPropertyName("auraName"), JsonIgnore(Condition = WhenWritingNull)]
    public string? AuraName { get; set; }

    [JsonPropertyName("auraTarget"), JsonIgnore(Condition = WhenWritingNull)]
    public string? AuraTarget { get; set; }

    [JsonPropertyName("timeout"), JsonIgnore(Condition = WhenWritingNull)]
    public int? Timeout { get; set; }

    [JsonPropertyName("isPercentage"), JsonIgnore(Condition = WhenWritingNull)]
    public bool? IsPercentage { get; set; }
}
