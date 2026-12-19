using System.Text.Json.Nodes;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

public class MonsterTests
{
    private const string Monsters = """
        [{"strMonName":" Moss Bat ","MonID":3,"MonMapID":11,"strFrame":"den","intHP":28,"intState":1,
          "intHPMax":30,"sRace":"Beast","strMonFileName":"bat.swf"},
         {"strMonName":"Wolf","MonID":4,"MonMapID":12,"strFrame":"DEN","intHP":0,"intState":2},
         {"strMonName":"Moss Bat","MonID":3,"MonMapID":13,"strFrame":"Clearing","intHP":27,"intState":0},
         {"strMonName":"Moss Bat","MonID":3,"MonMapID":14,"strFrame":" Den ","intHP":10,"intState":2}]
        """;

    private static Offline Forest() => new(new Dictionary<string, JsonNode?>
    {
        ["flash.selectArrayObjects:world.map.currentScene.labels"] = """["Clearing","Den","Empty","DEN","Den"]""",
        ["skua.getMonsters:"] = Monsters,
        ["skua.currentMonsters"] = new JsonObject { ["cell"] = "Den", ["monsters"] = Monsters },
        ["skua.availableMonsters:"] = """
            [{"strMonName":" Fox ","MonID":5,"MonMapID":19,"strFrame":"Den","intHP":4,"intState":1}]
            """,
    });

    [Fact]
    public void The_current_cell_includes_defeated_monsters_and_ignores_case_but_not_spaces()
    {
        var game = Forest();
        var current = game.Bot().Monsters.CurrentMonsters;

        Assert.Equal([11, 12], current.Select(monster => monster.MapID));
        Assert.True(current[0].Alive);
        Assert.False(current[1].Alive);
        Assert.Equal("currentMonsters", Assert.Single(game.Calls)["op"]?.ToString());
    }

    [Fact]
    public void Cell_groups_follow_the_map_labels_including_empty_cells_and_distinct_spellings()
    {
        var game = Forest();
        var cells = game.Bot().Monsters.GetCellMonsters();

        Assert.Equal(["Clearing", "Den", "Empty", "DEN"], cells.Keys);
        Assert.Equal(13, Assert.Single(cells["Clearing"]).MapID);
        Assert.Equal([11, 12], cells["Den"].Select(monster => monster.MapID));
        Assert.Equivalent(cells["Den"], cells["DEN"], strict: true);
        Assert.Equal([11, 12], cells["DEN"].Select(monster => monster.MapID));
        cells["Den"][0].HP = 0;
        Assert.Equal(28, cells["DEN"][0].HP);
        Assert.Empty(cells["Empty"]);
        Assert.False(cells.ContainsKey("den"));
        Assert.Collection(game.Calls,
            labels => Assert.Equal("""["world.map.currentScene.labels","name"]""", labels["args"]?.ToJsonString()),
            map => Assert.Equal("skua.getMonsters", map["function"]?.ToString()));
    }

    [Fact]
    public void Map_queries_keep_monster_ids_separate_from_spawn_ids()
    {
        var game = Forest();
        var monsters = game.Bot().Monsters;

        Assert.Equal([11, 12, 13, 14], monsters.MapMonsters.Select(monster => monster.MapID));
        Assert.Equal([11, 12], monsters.GetMonstersByCell("DeN").Select(monster => monster.MapID));
        Assert.True(monsters.TryGetMonster("moss bat", out var bat));
        Assert.Equal(11, bat?.MapID);
        Assert.False(monsters.TryGetMonster(11, out var missing));
        Assert.Null(missing);
        Assert.Equal(["den", " Den "], monsters.GetLivingMonsterCells(3));
        Assert.Equal(5, game.Calls.Count);
        Assert.All(game.Calls, call => Assert.Equal("skua.getMonsters", call["function"]?.ToString()));
    }

    [Fact]
    public void Available_monsters_come_directly_from_the_attackable_list()
    {
        var game = Forest();
        var bot = game.Bot();

        Assert.Equal(19, Assert.Single(bot.Monsters.CurrentAvailableMonsters).MapID);
        Assert.True(bot.Monsters.Exists("*"));
        Assert.True(bot.Monsters.Exists("fox"));
        Assert.True(bot.Monsters.Exists(5));
        Assert.True(bot.Monsters.Exists(19));
        Assert.False(bot.Monsters.Exists("Moss Bat"));
        Assert.Equal(6, game.Calls.Count);
        Assert.All(game.Calls, call =>
        {
            Assert.Equal("skua.availableMonsters", call["function"]?.ToString());
            Assert.Empty(call["args"]!.AsArray());
        });
    }

    [Theory]
    [InlineData(null)]
    [InlineData("null")]
    [InlineData("[]")]
    [InlineData("invalid")]
    public void Missing_lists_skip_dependent_reads(string? reply)
    {
        var game = new Offline((key, _) => key == "skua.currentMonsters" ? new JsonObject { ["monsters"] = reply } : reply);
        var monsters = game.Bot().Monsters;

        Assert.Empty(monsters.CurrentMonsters);
        Assert.Empty(monsters.CurrentAvailableMonsters);
        Assert.Empty(monsters.GetCellMonsters());
        Assert.Equal(["currentMonsters", "skua.availableMonsters", "flash.selectArrayObjects"],
            game.Calls.Select(call => (string?)(call["function"] ?? call["op"])));
    }

    [Fact]
    public void A_null_monster_still_fails_the_current_cell_query()
    {
        var game = new Offline((_, _) => new JsonObject { ["monsters"] = "[null]" });
        var monsters = game.Bot().Monsters;

        Assert.Throws<NullReferenceException>(() => monsters.CurrentMonsters);
        Assert.Equal("currentMonsters", Assert.Single(game.Calls)["op"]?.ToString());
    }

    [Fact]
    public void A_failed_monster_read_preserves_the_known_cells()
    {
        var game = new Offline((key, _) => key == "flash.selectArrayObjects:world.map.currentScene.labels"
            ? """["Den"]"""
            : throw new MiraException("Offline"));
        var monsters = game.Bot().Monsters;

        Assert.Empty(monsters.MapMonsters);
        Assert.Empty(monsters.CurrentAvailableMonsters);
        Assert.Empty(monsters.GetCellMonsters()["Den"]);
        Assert.Equal(4, game.Calls.Count);
    }
}
