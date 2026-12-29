using System.Text.Json.Nodes;
using Skua.Core.Models;
using Skua.Core.Models.Items;

namespace Mira.Skua.Tests;

public class HeadlessTests
{
    [Fact]
    public void Headless_rows_decode_through_the_script_api()
    {
        var file = Path.Combine(AppContext.BaseDirectory, "Fixtures", "headless-v1.json");
        var rows = JsonNode.Parse(File.ReadAllText(file))!.AsObject();
        var bot = new Offline((key, _) => key switch
        {
            "skua.selfAuras" => new JsonObject { ["auras"] = rows[key]!.ToJsonString() },
            "flash.getGameObject:world.shopinfo.ShopID" => rows["world.shopinfo"]!["ShopID"]!.ToJsonString(),
            "flash.getGameObject:world.shopinfo.sName" => rows["world.shopinfo"]!["sName"]!.ToJsonString(),
            "flash.getGameObject:world.shopinfo.items" => rows["world.shopinfo"]!["items"]!.ToJsonString(),
            _ => rows[key["flash.getGameObject:".Length..]]!.ToJsonString(),
        }).Bot();

        var item = Assert.Single(bot.Inventory.Items);
        Assert.Equal((8, 700, "Pin", "Brass", 3, 5), (item.ID, item.CharItemID, item.Name, item.Description, item.Quantity, item.MaxStack));
        Assert.Equal((ItemCategory.Cape, "ba", "pin", "pin.swf", "ink"), (item.Category, item.ItemGroup, item.FileName, item.FileLink, item.Meta));
        Assert.Equal((16, 419, 6, 7), (item.EnhancementPatternID, item.ProcID, item.Level, item.EnhancementLevel));
        Assert.True(item.Equipped && item.Wearing && item.Coins && item.Upgrade);
        Assert.False(item.House || item.Temp);
        var house = Assert.Single(bot.House.Items);
        Assert.Equal((9, "Lamp", "Floor Item", true, 0), (house.ID, house.Name, house.CategoryString, house.House, house.ProcID));
        var bank = Assert.Single(bot.Bank.Items);
        Assert.Equal((10, 701, "Ring", 4, 0, 0), (bank.ID, bank.CharItemID, bank.Name, bank.Quantity, bank.EnhancementLevel, bank.ProcID));

        var quests = bot.Quests.Tree;
        var quest = Assert.Single(quests, q => q.ID == 12);
        Assert.Equal(("Light", "Find pins", "Done", "c", 7, 2), (quest.Name, quest.Description, quest.EndText, quest.Status, quest.Slot, quest.Value));
        Assert.Equal((true, "id0", 3, true, 10), (quest.Once, quest.Field, quest.Index, quest.Upgrade, quest.Level));
        Assert.Equal((15, 90, 5, 30, 50, 60), (quest.RequiredClassID, quest.RequiredClassPoints, quest.RequiredFactionId, quest.RequiredFactionRep, quest.Gold, quest.XP));
        var need = Assert.Single(quest.Requirements);
        Assert.Equal((8, "Pin", 2), (need.ID, need.Name, need.Quantity));
        var required = Assert.Single(quest.AcceptRequirements);
        Assert.Equal((7, "Badge", 1), (required.ID, required.Name, required.Quantity));
        Assert.Equal(["Star", "Moon", "Sun", "Sky"], quest.Rewards.OrderBy(row => row.ID).Select(row => row.Name));
        var reward = Assert.Single(quest.SimpleRewards);
        Assert.Equal((3, 1, 12.5, 2), (reward.ID, reward.Quantity, reward.Rate, reward.Type));
        var inactive = Assert.Single(quests, q => q.ID == 13);
        Assert.False(inactive.Active);
        Assert.Empty(inactive.Requirements);
        Assert.Empty(inactive.AcceptRequirements);
        Assert.Empty(inactive.Rewards);

        Assert.Equal((45, "Forge"), (bot.Shops.ID, bot.Shops.Name));
        var listing = Assert.Single(bot.Shops.Items);
        var raw = Assert.Single(bot.Flash.GetGameObject<List<Newtonsoft.Json.Linq.JObject>>("world.shopinfo.items")!);
        Assert.Equal("Light", (string?)raw["sQuest"]);
        Assert.Equal((32, 13, "Shield", 20, 80, "Vale", 300),
            (listing.ID, listing.ShopItemID, listing.Name, listing.Level, listing.Cost, listing.Faction, listing.RequiredReputation));
        Assert.Equal((7, "Shard", 3d), (listing.TokenID, listing.TokenName, listing.TokenQuantity));
        var material = Assert.Single(listing.Requirements);
        Assert.Equal((8, "Pin", 12), (material.ID, material.Name, material.Quantity));

        var skills = bot.Player.Skills!;
        Assert.Equal(["Strike", "Mist", "Two", "Three", "Four", "Bottle"], skills.Select(s => s.Name));
        Assert.True(skills[0].Auto);
        Assert.Equal([""], skills[0].Animations);
        var mist = skills[1];
        Assert.Equal(["Cast", "Glow"], mist.Animations);
        Assert.Equal(("Slow", 1.25, "fog", 500, 12, true), (mist.Description, mist.Damage, mist.Icon, mist.Range, mist.MP, mist.IsOk));
        Assert.Equal(("m", 1, 4, 2700, true, 0L), (mist.Type, mist.MinTargets, mist.MaxTargets, mist.Cooldown, mist.Locked, mist.LastUse));
        var aura = Assert.Single(bot.Self.Auras);
        Assert.Equal(("Guard", 3f, "shell", "s", "cycle_"), (aura.Name, aura.Value, aura.Icon, aura.Type, aura.cLeaf));
        Assert.Equal((5, 100000L, true, "buff"), (aura.Duration, aura.UnixTimeStamp, aura.IsNew, aura.Category));
        Assert.Equal(105000, aura.ExpiresAt.ToUnixTimeMilliseconds());

        var factions = bot.Reputation.FactionList;
        var tide = factions[0];
        Assert.Equal((5, "Tide", 2, 1200, 300, 2700), (tide.ID, tide.Name, tide.Rank, tide.TotalRep, tide.Rep, tide.RequiredRep));
        Assert.Equal((10, 0, 0), (factions[1].Rank, factions[1].Rep, factions[1].RequiredRep));
        var server = Assert.Single(bot.Servers.ServerList);
        Assert.Equal(("North", "example.test", 5588, 12, 100), (server.Name, server.IP, server.Port, server.PlayerCount, server.MaxPlayers));
        Assert.Equal((true, true, 2, 5), (server.Online, server.Upgrade, server.ChatLevel, server.Level));
        var action = bot.Flash.GetGameObject<GameActionLock>("world.lock.buyItem");
        Assert.Equal((0L, 1000L), (action.TS, action.CD));
    }
}
