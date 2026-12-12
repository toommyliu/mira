using System.Text.Json.Nodes;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

public class ReadTests
{
    [Fact]
    public void Identity_and_room_use_the_same_requests_as_mira_scripts()
    {
        var game = new Offline(new Dictionary<string, JsonNode?> { ["player.userId"] = 42, ["world.areaId"] = 375.0 });
        var bot = game.Bot();
        Assert.Equal(42, bot.Player.ID);
        Assert.Equal(375, bot.Map.RoomID);
        Assert.Equal(2, game.Calls.Count);

        var offline = new Offline((_, _) => throw new MiraException("Offline")).Bot();
        Assert.Equal(0, offline.Player.ID);
        Assert.Equal(0, offline.Map.RoomID);
        Assert.Empty(offline.Monsters.CurrentMonsters);
    }

    [Fact]
    public void Current_monsters_use_one_scoped_request_and_keep_skua_fields()
    {
        var game = new Offline((_, request) => request["function"]?.ToString() == "skua.getMonsters"
            && request["args"]?[0]?.GetValue<bool>() == true
            ? """[{"MonMapID":3,"strFrame":"Enter","strMonFileName":"frog.swf","intHP":7}]"""
            : null);
        var monster = Assert.Single(game.Bot().Monsters.CurrentMonsters);
        Assert.Equal(3, monster.MapID);
        Assert.Equal(7, monster.HP);
        Assert.Equal("frog.swf", monster.FileName);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Grouping_a_map_reads_cells_and_monsters_once_and_keeps_empty_cells()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.selectArrayObjects:world.map.currentScene.labels"] = """["Enter","r2","r3","r2"]""",
            ["skua.getMonsters:"] = """[{"MonMapID":3,"strFrame":"r2"},{"MonMapID":5,"strFrame":"r2"},{"MonMapID":6,"strFrame":"R2"}]""",
        });

        var cells = game.Bot().Monsters.GetCellMonsters();
        Assert.Equal(3, cells.Count);
        Assert.Empty(cells["Enter"]);
        Assert.Empty(cells["r3"]);
        Assert.Equal([3, 5], cells["r2"].Select(monster => monster.MapID));
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void Counts_use_matching_rows_but_get_item_still_returns_full_metadata()
    {
        var game = new Offline((key, request) => key switch
        {
            "skua.findItemsByName:world.myAvatar.tempitems" =>
                """[{"sName":" Dust ","iQty":2},{"sName":"Dust","iQty":7},{"sName":"dust","iQty":19}]""",
            "skua.findItemsById:world.myAvatar.items" => """[{"ItemID":3,"iQty":0,"sType":"Class","sDesc":"Rank one"}]""",
            "skua.findItemsById:world.bankinfo.items" => """[{"ItemID":5,"iQty":42}]""",
            _ => null
        });
        var bot = game.Bot();
        Assert.True(bot.TempInv.Contains("Dust", 7));
        Assert.False(bot.TempInv.Contains("Dust", 8));
        Assert.Equal(2, bot.TempInv.GetQuantity("Dust"));
        Assert.True(bot.Inventory.Contains(3, 100));
        Assert.Equal(42, bot.Bank.GetQuantity(5));
        Assert.Equal(5, game.Calls.Count);
        Assert.All(game.Calls, call => Assert.True(call["args"]![2]!.GetValue<bool>()));
        Assert.Equal("Rank one", bot.Inventory.GetItem(3)?.Description);
        Assert.False(game.Calls.Last()["args"]![2]!.GetValue<bool>());
    }
}
