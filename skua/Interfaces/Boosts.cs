using System.ComponentModel;
using Skua.Core.Models.Items;

namespace Skua.Core.Interfaces;

public interface IScriptBoost : INotifyPropertyChanged
{
    bool Enabled { get; }
    void Start();
    void Stop();
    ValueTask StopAsync();

    bool UsingBoosts => UseClassBoost || UseExperienceBoost || UseGoldBoost || UseReputationBoost;
    bool IsBoostActive(BoostType boost);
    void UseBoost(int id);
    int GetBoostID(BoostType boostType, bool searchBank = true);

    bool UseClassBoost { get; set; }
    int ClassBoostID { get; set; }
    void SetClassBoostID(bool searchBank = true) => ClassBoostID = GetBoostID(BoostType.Class, searchBank);

    bool UseGoldBoost { get; set; }
    int GoldBoostID { get; set; }
    void SetGoldBoostID(bool searchBank = true) => GoldBoostID = GetBoostID(BoostType.Gold, searchBank);

    bool UseExperienceBoost { get; set; }
    int ExperienceBoostID { get; set; }
    void SetExperienceBoostID(bool searchBank = true) => ExperienceBoostID = GetBoostID(BoostType.Experience, searchBank);

    bool UseReputationBoost { get; set; }
    int ReputationBoostID { get; set; }
    void SetReputationBoostID(bool searchBank = true) => ReputationBoostID = GetBoostID(BoostType.Reputation, searchBank);

    void SetAllBoostsIDs() => RefreshBoosts(searchBank: true);
    void SetAllBoostsIDs(bool searchBank) => RefreshBoosts(searchBank);

    private void RefreshBoosts(bool searchBank)
    {
        SetClassBoostID(searchBank);
        SetGoldBoostID(searchBank);
        SetExperienceBoostID(searchBank);
        SetReputationBoostID(searchBank);
    }
}
