using System.Drawing;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

public class PropertyTests
{
    [Fact]
    public void Each_property_takes_one_round_trip()
    {
        var fixtures = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Fixtures", "properties-v1.json")))!;
        void Check<T>(string name, T expected, Func<MiraBot, T> read)
        {
            var fixture = fixtures[name]!;
            var game = new Offline((_, _) => fixture["ok"]);
            Assert.Equal(expected, read(game.Bot()));
            Assert.True(JsonNode.DeepEquals(fixture["request"], Assert.Single(game.Calls)), name);
        }

        Check("bag", -2, bot => bot.Inventory.FreeSlots);
        Check("misc", 4, bot => bot.Inventory.MiscFreeSlots);
        Check("miscOverfull", -2, bot => bot.Inventory.MiscFreeSlots);
        Check("bank", 30, bot => bot.Bank.FreeSlots);
        Check("house", -13, bot => bot.House.FreeSlots);
        Check("position", new Point(31, -24), bot => bot.Player.Position);
        Check("mapName", "Town", bot => bot.Map.Name);
        Check("mapLoaded", true, bot => bot.Map.Loaded);
        Check("fullName", "Town-2", bot => bot.Map.FullName);
        Check("isConnected", true, bot => bot.Servers.IsConnected);
        Check("wait", true, bot => bot.Wait.ForQuestAccept(42));
        Check("currentMonsters", 4, bot => Assert.Single(bot.Monsters.CurrentMonsters).MapID);
        Check("self", "Haste", bot => Assert.Single(bot.Self.Auras).Name);
        Check("target", "Slow", bot => Assert.Single(bot.Target.Auras).Name);
    }

    [Theory]
    [InlineData("10.5", "-24", 0, -24)]
    [InlineData("\"31\"", null, 31, 0)]
    [InlineData(null, "8", 0, 8)]
    public void Position_defaults_each_axis_independently(string? x, string? y, int expectedX, int expectedY)
    {
        var game = new Offline((_, _) => new JsonObject { ["x"] = x, ["y"] = y });
        Assert.Equal(new Point(expectedX, expectedY), game.Bot().Player.Position);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Scalar_aura_queries_keep_each_name_intact()
    {
        var game = new Offline((key, _) => key switch
        {
            "skua.hasActiveAura:Target" => true,
            "skua.hasActiveAura:Self" => false,
            "skua.getAuraStacks:Self" => 3,
            _ => throw new InvalidOperationException(key),
        });
        var bot = game.Bot();
        Assert.True(bot.Target.HasAnyActiveAura(" A,B ", "Ward"));
        Assert.False(bot.Self.HasActiveAura("A,B"));
        Assert.Equal(3, bot.Self.GetAuraStacks("Ward"));
        Assert.Collection(game.Calls,
            call => Assert.Equal("""["Target",["A,B","Ward"]]""", call["args"]!.ToJsonString()),
            call => Assert.Equal("""["Self",["A,B"]]""", call["args"]!.ToJsonString()),
            call => Assert.Equal("""["Self","Ward"]""", call["args"]!.ToJsonString()));
    }

    [Theory]
    [InlineData("3.0", 3)]
    [InlineData("0.0", 0)]
    public void Aura_stacks_accept_flash_numbers(string raw, int expected)
    {
        var game = new Offline((_, _) => JsonNode.Parse(raw));
        Assert.Equal(expected, game.Bot().Self.GetAuraStacks("Ward"));
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Quest_lists_request_only_the_matching_rows()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.activeQuests:"] = """[{"QuestID":4,"status":1},{"QuestID":8,"status":"c"}]""",
            ["skua.completedQuests:"] = """[{"QuestID":8,"status":"c"}]""",
        });
        var quests = game.Bot().Quests;
        Assert.Equal([4, 8], quests.Active.Select(quest => quest.ID));
        Assert.Equal(8, Assert.Single(quests.Completed).ID);
        Assert.Equal(2, game.Calls.Count);
    }

    [Theory]
    [InlineData("cancel", false)]
    [InlineData("stop", false)]
    [InlineData("lateReply", false)]
    [InlineData("cancel", true)]
    [InlineData("stop", true)]
    [InlineData("lateReply", true)]
    public void Stopping_a_pending_self_aura_read_returns_no_auras(string response, bool scalar)
    {
        var game = new Offline((_, _) => scalar ? true : new JsonObject { ["auras"] = """[{"nam":"Haste"}]""" });
        var bot = game.Bot();
        game.BeforeReply = (_, cancel) =>
        {
            bot.Stop();
            if (response == "stop")
                throw new MiraException("the player has stopped");
            if (response == "cancel")
                cancel.ThrowIfCancellationRequested();
        };
        if (scalar)
            Assert.False(bot.Self.HasActiveAura("Haste"));
        else
            Assert.Empty(bot.Self.Auras);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Aura_lookup_errors_reach_the_script_after_reading_the_subject()
    {
        var game = new Offline((key, _) => key == "skua.selfAuras"
            ? new JsonObject { ["error"] = "Offline" }
            : throw new MiraException("Offline"));
        var bot = game.Bot();
        Assert.Equal("Offline", Assert.Throws<MiraException>(() => bot.Self.Auras).Message);
        Assert.Equal("Offline", Assert.Throws<MiraException>(() => bot.Target.Auras).Message);
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void Missing_values_keep_the_offline_defaults()
    {
        var game = new Offline();
        var bot = game.Bot();
        Assert.Equal(0, bot.Inventory.FreeSlots);
        Assert.Equal(0, bot.Inventory.MiscFreeSlots);
        Assert.Equal(0, bot.Bank.FreeSlots);
        Assert.Equal(0, bot.House.FreeSlots);
        Assert.Equal(Point.Empty, bot.Player.Position);
        Assert.Equal("", bot.Map.Name);
        Assert.False(bot.Map.Loaded);
        Assert.Equal("", bot.Map.FullName);
        Assert.False(bot.Servers.IsConnected);
        Assert.Empty(bot.Monsters.CurrentMonsters);
        Assert.Empty(bot.Self.Auras);
        Assert.Empty(bot.Target.Auras);
        Assert.Equal(12, game.Calls.Count);
    }

    [Fact]
    public void Stopping_still_allows_path_fallbacks_without_sending_any_requests()
    {
        var game = new Offline();
        var bot = game.Bot();
        bot.Stop();
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Inventory.FreeSlots);
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Inventory.MiscFreeSlots);
        Assert.Equal(0, bot.Bank.FreeSlots);
        Assert.Equal(0, bot.House.FreeSlots);
        Assert.Equal(Point.Empty, bot.Player.Position);
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Map.Name);
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Map.Loaded);
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Map.FullName);
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Servers.IsConnected);
        Assert.Empty(bot.Monsters.CurrentMonsters);
        Assert.Empty(bot.Self.Auras);
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Target.Auras);
        Assert.False(bot.Self.HasActiveAura("Haste"));
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Target.HasActiveAura("Haste"));
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void Path_reads_have_defaults_but_callback_errors_reach_the_script()
    {
        var game = new Offline((_, _) => throw new MiraException("Offline"));
        var bot = game.Bot();
        Assert.Throws<MiraException>(() => bot.Inventory.FreeSlots);
        Assert.Throws<MiraException>(() => bot.Inventory.MiscFreeSlots);
        Assert.Equal(0, bot.Bank.FreeSlots);
        Assert.Equal(0, bot.House.FreeSlots);
        Assert.Equal(Point.Empty, bot.Player.Position);
        Assert.Throws<MiraException>(() => bot.Map.Name);
        Assert.Throws<MiraException>(() => bot.Map.Loaded);
        Assert.Throws<MiraException>(() => bot.Map.FullName);
        Assert.Throws<MiraException>(() => bot.Servers.IsConnected);
        Assert.Empty(bot.Monsters.CurrentMonsters);
        Assert.Throws<MiraException>(() => bot.Target.Auras);
        Assert.Equal(11, game.Calls.Count);
    }
}
