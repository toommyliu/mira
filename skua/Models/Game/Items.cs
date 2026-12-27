using System.Runtime.Serialization;
using JsonPropertyName = System.Text.Json.Serialization.JsonPropertyNameAttribute;
using Newtonsoft.Json;
using Newtonsoft.Json.Converters;
using Skua.Core.Models.Converters;

namespace Skua.Core.Models.Items;

public enum BoostType
{
    Gold = 0,
    Class = 1,
    Reputation = 2,
    Experience = 3,
}

[DataContract, JsonConverter(typeof(StringEnumConverter))]
public enum ItemCategory
{
    Unknown = 0,
    Sword = 1,
    Axe = 2,
    Dagger = 3,
    Gun = 4,
    HandGun = 5,
    Rifle = 6,
    Bow = 7,
    Mace = 8,
    Gauntlet = 9,
    Polearm = 10,
    Staff = 11,
    Wand = 12,
    Whip = 13,
    Class = 14,
    Armor = 15,
    Helm = 16,
    Cape = 17,
    Pet = 18,
    Amulet = 19,
    Necklace = 20,
    Note = 21,
    Resource = 22,
    Item = 23,
    Misc = 24,
    [EnumMember(Value = "Quest Item")] QuestItem = 25,
    [EnumMember(Value = "Server Use")] ServerUse = 26,
    House = 27,
    [EnumMember(Value = "Wall Item")] WallItem = 28,
    [EnumMember(Value = "Floor Item")] FloorItem = 29,
    Enhancement = 30,
}

public class ItemBase
{
    [JsonProperty("ItemID")] public virtual int ID { get; set; }
    [JsonProperty("sName"), JsonConverter(typeof(TrimConverter))] public virtual string Name { get; set; }
    [JsonProperty("sDesc")] public virtual string Description { get; set; }
    [JsonProperty("iQty")] public virtual int Quantity { get; set; }
    [JsonProperty("iStk")] public virtual int MaxStack { get; set; }
    [JsonProperty("bUpg"), JsonConverter(typeof(StringBoolConverter))] public virtual bool Upgrade { get; set; }
    [JsonProperty("bWear"), JsonConverter(typeof(StringBoolConverter))] public virtual bool Wearing { get; set; }
    [JsonProperty("bCoins"), JsonConverter(typeof(StringBoolConverter))] public virtual bool Coins { get; set; }
    [JsonProperty("sType")] public virtual string CategoryString { get; set; }
    [JsonProperty("EnhPatternID")] public virtual int EnhancementPatternID { get; set; }
    [JsonProperty("ProcID"), JsonConverter(typeof(IntConverter))] public virtual int ProcID { get; set; }
    [JsonProperty("bHouse"), JsonConverter(typeof(StringBoolConverter))] public virtual bool House { get; set; }

    private ItemCategory? category;
    public virtual ItemCategory Category => category ??=
        Enum.TryParse<ItemCategory>(CategoryString, ignoreCase: true, out var parsed) ? parsed : ItemCategory.Unknown;

    [JsonProperty("bTemp"), JsonConverter(typeof(StringBoolConverter))] public virtual bool Temp { get; set; }
    [JsonProperty("sES")] public virtual string ItemGroup { get; set; }
    [JsonProperty("sLink")] public virtual string FileName { get; set; }
    [JsonProperty("sFile")] public virtual string FileLink { get; set; }
    [JsonProperty("sMeta")] public virtual string Meta { get; set; }

    public override string ToString()
    {
        var slot = ItemGroup switch
        {
            EquipmentSlot.Weapon => nameof(EquipmentSlot.Weapon),
            EquipmentSlot.Helm => nameof(EquipmentSlot.Helm),
            EquipmentSlot.Armor => nameof(EquipmentSlot.Armor),
            EquipmentSlot.Cape => nameof(EquipmentSlot.Cape),
            EquipmentSlot.Pet => nameof(EquipmentSlot.Pet),
            _ => "Item",
        };
        return $"[{ID}]\t({slot}) {Name} x{Quantity} {(Coins ? "AC " : "")}{(Upgrade ? "Member" : "")}";
    }

    public override bool Equals(object? obj) => obj is ItemBase item && item.ID == ID;
    public override int GetHashCode() => HashCode.Combine(ID);
}

public class InventoryItem : ItemBase
{
    [JsonProperty("CharItemID")] public int CharItemID { get; set; }
    [JsonProperty("bEquip"), JsonConverter(typeof(StringBoolConverter))] public bool Equipped { get; set; }
    [JsonProperty("iLvl")] public int Level { get; set; }
    [JsonProperty("EnhLvl")] public virtual int EnhancementLevel { get; set; }

    public override bool Equals(object? obj) => obj is InventoryItem item && item.CharItemID == CharItemID && base.Equals(item);
    public override int GetHashCode() => HashCode.Combine(ID, CharItemID);
}

public record MapItem(int ID, int QuestID, string MapFilePath, string MapName)
{
    public override string ToString() => $"ID [{ID}], Quest [{QuestID}]";
}

public sealed class JunkItemConfig
{
    [JsonPropertyName("ID")] public int ID { get; set; }
    [JsonPropertyName("Name")] public string Name { get; set; } = "";
    [JsonPropertyName("Category")] public string Category { get; set; } = "";
    [JsonPropertyName("Meta")] public string Meta { get; set; } = "";
}
