using System.Diagnostics.CodeAnalysis;
using Newtonsoft.Json;
using Skua.Core.Models.Converters;
using Skua.Core.Models.Items;

namespace Skua.Core.Models.Quests;

public class Quest
{
    [JsonProperty("oItems"), JsonConverter(typeof(DictionaryListConverter<int, ItemBase>))]
    private List<ItemBase> items = [];

    [JsonProperty("turnin")]
    private List<SimpleRequirement> turnIns = [];

    [JsonProperty("QuestID")] public int ID { get; set; }
    [JsonProperty("iSlot")] public int Slot { get; set; }
    [JsonProperty("iValue")] public int Value { get; set; }
    [JsonProperty("sName")] public string Name { get; set; }
    [JsonProperty("sDesc")] public string Description { get; set; }
    [JsonProperty("sEndText")] public string EndText { get; set; }
    [JsonProperty("bOnce"), JsonConverter(typeof(StringBoolConverter))] public bool Once { get; set; }
    [JsonProperty("sField")] public string Field { get; set; }
    [JsonProperty("iIndex")] public int Index { get; set; }
    [JsonProperty("bUpg"), JsonConverter(typeof(StringBoolConverter))] public bool Upgrade { get; set; }
    [JsonProperty("iLvl")] public int Level { get; set; }
    [JsonProperty("iClass")] public int RequiredClassID { get; set; }
    [JsonProperty("iReqCP")] public int RequiredClassPoints { get; set; }
    [JsonProperty("FactionID")] public int RequiredFactionId { get; set; }
    [JsonProperty("iReqRep")] public int RequiredFactionRep { get; set; }
    [JsonProperty("iGold")] public int Gold { get; set; }
    [JsonProperty("iExp")] public int XP { get; set; }
    [JsonProperty("status")] public string Status { get; set; }
    public bool Active => Status is not null;

    [JsonProperty("oReqd"), JsonConverter(typeof(DictionaryListConverter<int, ItemBase>))]
    public List<ItemBase> AcceptRequirements { get; set; } = [];

    public List<ItemBase> Requirements
    {
        get
        {
            if (field is null)
            {
                foreach (var item in items)
                    item.Quantity = TurnInQuantity(item.ID);
                field = [.. items];
            }
            return field;
        }
    }

    private int TurnInQuantity(int id)
    {
        foreach (var row in turnIns)
            if (row.ID == id)
                return row.Quantity;
        // Scripts see the same failure for a missing turn-in as for a null row.
        throw new NullReferenceException();
    }

    [JsonProperty("oRewards"), JsonConverter(typeof(QuestRewardConverter))]
    public List<ItemBase> Rewards { get; set; } = [];

    [JsonProperty("reward")] public List<SimpleReward> SimpleRewards { get; set; } = [];

    public override string ToString() => $"{Name} [{ID}]";
}

public class SimpleRequirement
{
    [JsonProperty("ItemID")] public int ID { get; set; }
    [JsonProperty("iQty")] public int Quantity { get; set; }
}

public class SimpleReward : ItemBase
{
    [JsonProperty("iRate")] public double Rate { get; set; }
    [JsonProperty("iType")] public int Type { get; set; }
}

public class QuestData : IEqualityComparer<QuestData>
{
    [JsonProperty("ID")] public int ID { get; set; }
    [JsonProperty("Slot")] public int Slot { get; set; }
    [JsonProperty("Value")] public int Value { get; set; }
    [JsonProperty("Name")] public string Name { get; set; }
    [JsonProperty("Once")] public bool Once { get; set; }
    [JsonProperty("Field")] public string Field { get; set; }
    [JsonProperty("Index")] public int Index { get; set; }
    [JsonProperty("Upgrade")] public bool Upgrade { get; set; }
    [JsonProperty("Level")] public int Level { get; set; }
    [JsonProperty("RequiredClassID")] public int RequiredClassID { get; set; }
    [JsonProperty("RequiredClassPoints")] public int RequiredClassPoints { get; set; }
    [JsonProperty("RequiredFactionId")] public int RequiredFactionId { get; set; }
    [JsonProperty("RequiredFactionRep")] public int RequiredFactionRep { get; set; }
    [JsonProperty("Gold")] public int Gold { get; set; }
    [JsonProperty("XP")] public int XP { get; set; }
    [JsonProperty("AcceptRequirements")] public List<ItemBase> AcceptRequirements { get; set; } = [];
    [JsonProperty("Requirements")] public List<ItemBase> Requirements { get; set; } = [];
    [JsonProperty("Rewards")] public List<ItemBase> Rewards { get; set; } = [];
    [JsonProperty("SimpleRewards")] public List<SimpleReward> SimpleRewards { get; set; } = [];

    public bool Equals(QuestData? x, QuestData? y) => x?.ID == y?.ID;
    public override bool Equals(object? obj) => obj is QuestData quest && quest.ID == ID;
    public int GetHashCode([DisallowNull] QuestData obj) => HashCode.Combine(obj.ID, obj.Name);
    public override int GetHashCode() => GetHashCode(this);
    public override string ToString() => Upgrade ? $"[{ID}] {Name} (Member)" : $"[{ID}] {Name}";
}
