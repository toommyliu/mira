using System.ComponentModel;
using Skua.Core.Models.Skills;

namespace Skua.Core.Interfaces;

public interface IAdvancedSkillContainer : INotifyPropertyChanged
{
    List<AdvancedSkill> LoadedSkills { get; set; }
    Dictionary<string, List<string>> GetAvailableClassModes();
    AdvancedSkill? GetClassModeSkills(string className, string mode);

    void Add(AdvancedSkill skill);
    void TryOverride(AdvancedSkill skill);
    void Remove(AdvancedSkill skill);
    void ResetSkillsSets();
    void LoadSkills();
    void SyncSkills();
    void Save();
}

public interface ISkillProvider
{
    int SkillCount { get; }
    bool ResetOnTarget { get; set; }
    (int, int) GetNextSkill();

    /// <summary>
    /// Return true to attempt the skill or null to try the next step immediately.
    /// Returning false ends the turn in WaitForCooldown mode and skips this step in UseIfAvailable mode.
    /// </summary>
    bool? ShouldUseSkill(int skillIndex, bool canUse);

    bool OnTargetReset();
    void OnPlayerDeath();
    void Stop();
    void Load(string file);
    void Save(string file);
}

public interface IScriptSkill
{
    bool CanUseSkill(int index);
    bool UseSkill(int index);
    int SkillCooldownRemaining(int index);
    int GlobalCooldownRemaining();

    ISkillProvider BaseProvider { get; }
    ISkillProvider? OverrideProvider { get; set; }
    void SetProvider(ISkillProvider provider);
    void UseBaseProvider();

    bool TimerRunning { get; }
    void Start();
    void Pause();
    void Resume();
    void Stop();

    SkillUseMode SkillUseMode { get; set; }

    /// <summary>Time between skill checks in milliseconds.</summary>
    int SkillInterval { get; set; }

    /// <summary>Maximum number of skill intervals to wait for a cooldown. A nonpositive value removes the limit.</summary>
    int SkillTimeout { get; set; }

    /// <summary>Cooldown timeout in milliseconds. The default setter rounds a positive duration up to whole intervals.</summary>
    int SkillTimeoutMs
    {
        get
        {
            if (SkillTimeout <= 0)
                return SkillTimeout;

            long duration = (long)SkillTimeout * Math.Max(SkillInterval, 1);
            return int.CreateSaturating(duration);
        }
        set
        {
            if (value <= 0)
            {
                SkillTimeout = value;
                return;
            }

            long roundedUp = value + (long)Math.Max(SkillInterval, 1) - 1;
            SkillTimeout = (int)(roundedUp / Math.Max(SkillInterval, 1));
        }
    }

    void LoadAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable);
    void LoadAdvanced(string className, string mode, bool autoEquip = true);
    void LoadAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base);

    void StartAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable)
    {
        LoadAdvanced(skills, skillTimeout, skillMode);
        Start();
    }

    void StartAdvanced(string className, string mode, bool autoEquip = true)
    {
        LoadAdvanced(className, mode, autoEquip);
        Start();
    }

    void StartAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base)
    {
        LoadAdvanced(className, autoEquip, useMode);
        Start();
    }
}
