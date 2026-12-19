using System.Text.Json.Nodes;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Models.Converters;
using Skua.Core.Models.Items;
using Skua.Core.Models.Quests;
using Skua.Core.Models.Shops;

namespace Mira.Skua.Tests;

public class ItemModelTests
{
    [Fact]
    public void A_bag_lookup_returns_the_equipment_and_enhancement_in_one_read()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.findItemsById:world.myAvatar.items"] = """
                [{"ItemID":8,"CharItemID":700,"sName":"  Pin  ","sDesc":" Brass ","sType":"cApE","sES":"BA",
                  "iQty":3,"iStk":5,"bEquip":"1","bUpg":1,"bWear":true,"bCoins":"TrUe","bHouse":"0","bTemp":"false",
                  "EnhPatternID":16,"ProcID":" 419 ","iLvl":6,"EnhLvl":7,"sLink":"pin","sFile":"pin.swf","sMeta":"ink"}]
                """,
        });

        var item = game.Bot().Inventory.GetItem(8);

        Assert.NotNull(item);
        Assert.Equal((8, 700, "Pin", " Brass ", 3, 5), (item.ID, item.CharItemID, item.Name, item.Description, item.Quantity, item.MaxStack));
        Assert.Equal(("BA", "pin", "pin.swf", "ink"), (item.ItemGroup, item.FileName, item.FileLink, item.Meta));
        Assert.Equal((16, 419, 6, 7), (item.EnhancementPatternID, item.ProcID, item.Level, item.EnhancementLevel));
        Assert.True(item.Equipped);
        Assert.True(item.Wearing);
        Assert.False(item.House);
        Assert.False(item.Temp);
        Assert.Equal("[8]\t(Cape) Pin x3 AC Member", item.ToString());

        item.Name = " Pin ";
        var json = JObject.FromObject(item);
        Assert.Equal(" Pin ", (string?)json["sName"]);
        Assert.Equal("Cape", (string?)json["Category"]);
        Assert.Equal("cApE", (string?)json["sType"]);
        Assert.Equal("1", (string?)json["bCoins"]);
        Assert.Equal("0", (string?)json["bTemp"]);
        Assert.Equal(JTokenType.Integer, json["ProcID"]!.Type);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void The_first_category_read_parses_the_enum_name_and_keeps_the_result()
    {
        var item = new ItemBase { CategoryString = " questitem " };
        Assert.Equal(ItemCategory.QuestItem, item.Category);
        item.CategoryString = "Sword";
        Assert.Equal(ItemCategory.QuestItem, item.Category);
        Assert.Equal("\"Quest Item\"", JsonConvert.SerializeObject(item.Category));
        Assert.Equal(ItemCategory.Unknown, new ItemBase { CategoryString = "Quest Item" }.Category);
        Assert.Equal(ItemCategory.ServerUse, new ItemBase { CategoryString = "26" }.Category);
        Assert.Equal(ItemCategory.WallItem, JsonConvert.DeserializeObject<ItemCategory>("\"Wall Item\""));
        Assert.Equal(29, (int)ItemCategory.FloorItem);
        Assert.Equal(3, (int)BoostType.Experience);
    }

    [Fact]
    public void Absent_values_differ_from_bad_proc_ids_and_untrimmed_flags()
    {
        var item = new ItemBase();
        Assert.Null(item.Name);
        Assert.Equal(0, item.ProcID);
        Assert.Equal("[0]\t(Item)  x0 ", item.ToString());

        JsonConvert.PopulateObject("""{"sName":null,"ProcID":null,"bTemp":" 1 ","bUpg":" true ","bCoins":2}""", item);
        Assert.Null(item.Name);
        Assert.Equal(1, item.ProcID);
        Assert.False(item.Temp);
        Assert.False(item.Upgrade);
        Assert.False(item.Coins);
        Assert.Equal(1, JsonConvert.DeserializeObject<ItemBase>("""{"ProcID":"2147483648"}""")!.ProcID);
        Assert.Throws<InvalidCastException>(() => JsonConvert.DeserializeObject<ItemBase>("""{"sName":5}"""));
        Assert.Throws<JsonSerializationException>(() => JsonConvert.DeserializeObject<ItemBase>("""{"bUpg":[]}"""));
    }

    [Fact]
    public void Container_rows_distinguish_copies_of_the_same_item()
    {
        var item = new ItemBase { ID = 9 };
        var bag = new InventoryItem { ID = 9, CharItemID = 1 };
        var shop = new ShopItem { ID = 9, ShopItemID = 3 };

        Assert.True(item.Equals(bag));
        Assert.False(bag.Equals(item));
        Assert.True(item.Equals(shop));
        Assert.False(shop.Equals(item));
        Assert.NotEqual(bag, new InventoryItem { ID = 9, CharItemID = 2 });
        Assert.NotEqual(shop, new ShopItem { ID = 9, ShopItemID = 4 });
        Assert.Equal(bag, new InventoryItem { ID = 9, CharItemID = 1, Quantity = 2 });
        Assert.Equal(HashCode.Combine(9, 1), bag.GetHashCode());
        Assert.Equal(HashCode.Combine(9, 3), shop.GetHashCode());
    }

    [Fact]
    public void Shop_rows_keep_token_costs_separate_from_merge_materials()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:world.shopinfo.items"] = """
                [{"ItemID":32,"ShopItemID":13,"iLvl":20,"iCost":80,"sFaction":" Vale ","iReqRep":300,
                  "TokID":7,"TokName":"Shard","TokQty":1.5,"turnin":[{"ItemID":8,"iQty":12}]}]
                """,
        });
        var items = game.Bot().Shops.Items;
        var shop = new ShopInfo(id: 5, name: "Weaver", items: items);
        var row = Assert.Single(shop.Items);

        Assert.Equal((32, 13, 20, 80, " Vale ", 300), (row.ID, row.ShopItemID, row.Level, row.Cost, row.Faction, row.RequiredReputation));
        Assert.Equal((7, "Shard", 1.5), (row.TokenID, row.TokenName, row.TokenQuantity));
        var material = Assert.Single(row.Requirements);
        Assert.Equal((8, 12), (material.ID, material.Quantity));
        Assert.Same(items, shop.Items);
        Assert.Equal("Weaver [5]", shop.ToString());
        Assert.Equal(shop, new ShopInfo(5, "Cloth", []));
        Assert.Equal(HashCode.Combine(5, "Weaver"), shop.GetHashCode());
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Quest_requirements_use_the_first_turn_in_per_id_and_keep_item_order()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:world.questTree.12"] = """
                {"QuestID":12,"sName":" Lost ","status":"","bOnce":"true","bUpg":"1","sField":"iw0","iIndex":6,
                 "iSlot":-1,"iValue":3,"sDesc":"Start","sEndText":"End","iLvl":8,"iClass":5,"iReqCP":40,
                 "FactionID":4,"iReqRep":230,"iGold":90,"iExp":11,"oReqd":{"7":{"ItemID":7,"iQty":2}},
                 "oItems":{"9":{"ItemID":9,"sName":"Sand","iQty":45},"3":{"ItemID":3,"sName":"Pearl"}},
                 "turnin":[{"ItemID":3,"iQty":1},{"ItemID":9,"iQty":4},{"ItemID":9,"iQty":8},{"ItemID":6,"iQty":2}]}
                """,
        });

        Assert.True(game.Bot().Quests.TryGetQuest(12, out var quest));
        Assert.NotNull(quest);
        Assert.True(quest.Active);
        Assert.True(quest.Once);
        Assert.True(quest.Upgrade);
        Assert.Equal(" Lost  [12]", quest.ToString());
        Assert.Equal(("Start", "End", "iw0", 6, -1, 3), (quest.Description, quest.EndText, quest.Field, quest.Index, quest.Slot, quest.Value));
        Assert.Equal((8, 5, 40, 4, 230, 90, 11), (quest.Level, quest.RequiredClassID, quest.RequiredClassPoints, quest.RequiredFactionId, quest.RequiredFactionRep, quest.Gold, quest.XP));
        Assert.Equal(7, Assert.Single(quest.AcceptRequirements).ID);

        var requirements = quest.Requirements;
        Assert.Equal([(9, 4), (3, 1)], requirements.Select(item => (item.ID, item.Quantity)));
        requirements[0].Quantity = 5;
        requirements.RemoveAt(1);
        Assert.Same(requirements, quest.Requirements);
        var json = JObject.FromObject(quest);
        Assert.Equal(5, (int)json["oItems"]![0]!["iQty"]!);
        Assert.Equal(2, json["oItems"]!.Count());
        Assert.Single((JArray)json["Requirements"]!);
        Assert.Equal(4, json["turnin"]!.Count());
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Reward_groups_flatten_in_wire_order_without_losing_duplicate_ids()
    {
        var quest = JsonConvert.DeserializeObject<Quest>("""
            {"oRewards":{"itemsC":{"3":{"ItemID":3},"1":{"ItemID":1}},"itemsS":{"3":{"ItemID":3}}},
             "reward":[{"ItemID":3,"iRate":87.5,"iType":2}]}
            """)!;

        Assert.False(quest.Active);
        Assert.Equal([3, 1, 3], quest.Rewards.Select(item => item.ID));
        var roll = Assert.Single(quest.SimpleRewards);
        Assert.Equal((3, 87.5, 2), (roll.ID, roll.Rate, roll.Type));
        Assert.Equal(JTokenType.Array, JObject.FromObject(quest)["oRewards"]!.Type);
    }

    [Fact]
    public void Bad_item_tables_fail_on_read_but_a_missing_turn_in_fails_on_access()
    {
        Assert.Throws<JsonSerializationException>(() => JsonConvert.DeserializeObject<Quest>("""{"oReqd":[]}"""));
        Assert.Throws<JsonSerializationException>(() => JsonConvert.DeserializeObject<Quest>("""{"oRewards":{"itemsC":{"bad":{}}}}"""));
        Assert.Throws<NullReferenceException>(() => JsonConvert.DeserializeObject<Quest>("""{"oRewards":{"itemsS":null}}"""));

        var quest = JsonConvert.DeserializeObject<Quest>("""{"oItems":{"3":{"ItemID":3}},"turnin":[{"ItemID":8}]}""")!;
        Assert.Throws<NullReferenceException>(() => quest.Requirements);
        Assert.Throws<NullReferenceException>(() => quest.Requirements);
    }

    [Fact]
    public void Cached_quests_use_script_names_and_an_id_comparer()
    {
        var cached = JsonConvert.DeserializeObject<QuestData>("""
            {"ID":4,"Name":"Spindle","Once":true,"Requirements":[{"ItemID":5,"iQty":7}],"SimpleRewards":[{"iRate":12.5}]}
            """)!;
        Assert.Equal("[4] Spindle", cached.ToString());
        cached.Upgrade = true;
        Assert.Equal("[4] Spindle (Member)", cached.ToString());
        Assert.True(cached.Once);
        Assert.Equal(7, Assert.Single(cached.Requirements).Quantity);
        Assert.Equal(12.5, Assert.Single(cached.SimpleRewards).Rate);
        Assert.Empty(cached.AcceptRequirements);
        Assert.Empty(cached.Rewards);
        Assert.Equal(cached, new QuestData { ID = 4, Name = "Thread" });
        Assert.True(cached.Equals(x: null, y: null));
        Assert.False(cached.Equals(cached, null));
        var other = new QuestData { ID = 2, Name = "Loom" };
        Assert.Equal(HashCode.Combine(2, "Loom"), cached.GetHashCode(obj: other));
    }

    [Fact]
    public void Custom_scripts_can_use_map_records_junk_settings_and_other_dictionary_keys()
    {
        var map = new MapItem(ID: 8, QuestID: 9, MapFilePath: "hill.swf", MapName: "Hill");
        Assert.Equal("ID [8], Quest [9]", map.ToString());
        Assert.NotEqual(map, map with { MapName = "hill" });
        var junk = System.Text.Json.JsonSerializer.Deserialize<JunkItemConfig>("""{"ID":8}""", System.Text.Json.JsonSerializerOptions.Web)!;
        Assert.Equal((8, "", "", ""), (junk.ID, junk.Name, junk.Category, junk.Meta));

        var values = JsonConvert.DeserializeObject<List<string>>("""{"west":"Oak","east":"Pine"}""", new DictionaryListConverter<string, string>());
        Assert.Equal(["Oak", "Pine"], values);
    }
}
