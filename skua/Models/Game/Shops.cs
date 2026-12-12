using Newtonsoft.Json;
using Skua.Core.Models.Items;

namespace Skua.Core.Models.Shops;

public class ShopInfo(int id, string name, List<ShopItem> items)
{
    public int ID { get; set; } = id;
    public string Name { get; set; } = name;
    public List<ShopItem> Items { get; set; } = items;

    public override string ToString() => $"{Name} [{ID}]";
    public override bool Equals(object? obj) => obj is ShopInfo shop && shop.ID == ID;
    public override int GetHashCode() => HashCode.Combine(ID, Name);
}

public class ShopItem : ItemBase
{
    [JsonProperty("ShopItemID")] public int ShopItemID { get; set; }
    [JsonProperty("iCost")] public int Cost { get; set; }
    [JsonProperty("iLvl")] public int Level { get; set; }
    [JsonProperty("sFaction")] public string Faction { get; set; } = "";
    [JsonProperty("iReqRep")] public int RequiredReputation { get; set; }
    [JsonProperty("turnin")] public List<ItemBase> Requirements { get; set; } = [];
    [JsonProperty("TokID")] public int TokenID { get; set; }
    [JsonProperty("TokQty")] public double TokenQuantity { get; set; }
    [JsonProperty("TokName")] public string TokenName { get; set; } = "";

    public override bool Equals(object? obj) => obj is ShopItem item && item.ShopItemID == ShopItemID && base.Equals(item);
    public override int GetHashCode() => HashCode.Combine(ID, ShopItemID);
}
