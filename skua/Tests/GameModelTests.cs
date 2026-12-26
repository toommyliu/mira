using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Models.Auras;
using Skua.Core.Models.Factions;
using Skua.Core.Models.Servers;

namespace Mira.Skua.Tests;

public class GameModelTests
{
    [Fact]
    public void Player_exists_checks_one_snapshot_of_the_room()
    {
        var game = new Offline(new Dictionary<string, JsonNode?> { ["flash.getGameObject:world.areaUsers"] = """["Hero"]""" });

        Assert.True(game.Bot().Map.PlayerExists("hero"));
        Assert.Single(game.Calls);
    }

    [Fact]
    public void An_aura_uses_milliseconds_for_its_start_and_seconds_for_its_duration()
    {
        var aura = JsonConvert.DeserializeObject<Aura>("""
            {"nam":"Mist","ts":1234,"dur":5,"cLeaf":"p:7","potionType":null,"msgOn":"  "}
            """)!;

        Assert.Equal(DateTimeOffset.UnixEpoch.AddMilliseconds(1234), aura.TimeStamp);
        Assert.Equal(DateTimeOffset.UnixEpoch.AddMilliseconds(6234), aura.ExpiresAt);
        Assert.Equal(0, aura.RemainingTime);
        Assert.True(aura.IsNew);
        Assert.Equal("Mist (x1)", aura.ToString());
        Assert.Null(aura.PotionType);
        Assert.Equal("  ", aura.MsgOn);
        Assert.Equal("", aura.Icon);

        aura.Value = 2.5f;
        var json = JObject.Parse(aura.ToJson(formatting: Formatting.Indented));
        Assert.Equal(2.5f, (float)json["val"]!);
        Assert.Equal("p:7", (string?)json["cLeaf"]);
        Assert.Null(json["RemainingTime"]);
        Assert.Null(json["ExpiresAt"]);
        Assert.Null(json["TimeStamp"]);
    }

    [Fact]
    public void A_fractional_duration_keeps_the_other_auras_and_exposes_whole_seconds()
    {
        const string rows = """[{"nam":"Haste","dur":4.75},{"nam":"Ward","dur":6}]""";
        var bot = new Offline(answers: new()
        {
            ["skua.selfAuras"] = new JsonObject { ["auras"] = rows },
            ["skua.targetAuras"] = rows,
        }).Bot();

        Assert.Equal([4, 6], bot.Self.Auras.Select(aura => aura.Duration));
        Assert.Equal(["Haste", "Ward"], bot.Target.Auras.Select(aura => aura.Name));
    }

    [Fact]
    public void Invalid_aura_durations_are_handled_as_malformed_data()
    {
        var bot = new Offline(answers: new()
        {
            ["skua.targetAuras"] = """[{"nam":"Mist","dur":3.1e38}]""",
        }).Bot();
        Assert.Empty(bot.Target.Auras);
    }

    [Fact]
    public void The_aura_clock_handles_missing_and_out_of_range_timestamps()
    {
        var aura = new Aura();
        Assert.Equal(DateTimeOffset.MinValue, aura.TimeStamp);
        aura.UnixTimeStamp = -1;
        Assert.Equal(DateTimeOffset.MinValue, aura.TimeStamp);
        aura.UnixTimeStamp = DateTimeOffset.MaxValue.ToUnixTimeMilliseconds();
        Assert.Equal(int.MaxValue, aura.RemainingTime);
        aura.Duration = 1;
        Assert.Throws<ArgumentOutOfRangeException>(() => aura.ExpiresAt);
    }

    [Fact]
    public void The_target_snapshot_keeps_fractional_seconds_and_the_displayed_stack_count()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.GetAuraSnapshots:Target"] = """
                [{"nam":"Fog","n":4,"dur":8.25,"remaining":1.875,"persist":true,"desc":" Slows ","icon":null}]
                """,
        });

        var fog = game.Bot().Target.GetAuraSnapshot("fog");

        Assert.NotNull(fog);
        Assert.Equal(4, fog.Stacks);
        Assert.Equal(8.25, fog.Duration);
        Assert.Equal(1.875, fog.RemainingTime);
        Assert.True(fog.Persistent);
        Assert.Equal(" Slows ", fog.Description);
        Assert.Null(fog.Icon);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Target_liveness_tracks_edits_to_both_health_and_state()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.getTargetMonster:"] = """
                {"MonID":4,"MonMapID":17,"strMonName":"Owl","strFrame":" East ","sRace":"Beast",
                 "strMonFileName":"owl.swf","intHP":6,"intHPMax":20,"intState":2}
                """,
        });

        var target = game.Bot().Player.Target;

        Assert.NotNull(target);
        Assert.Equal("Owl [4] [17,  East ]", target.ToString());
        Assert.Equal(("Beast", "owl.swf", 20), (target.Race, target.FileName, target.MaxHP));
        Assert.True(target.Alive);
        target.HP = 0;
        Assert.False(target.Alive);
        target.HP = 1;
        target.State = -1;
        Assert.False(target.Alive);
        target.State = 1;
        Assert.True(target.Alive);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void A_map_player_includes_position_and_stats_in_the_same_read()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:world.uoTree"] = """
                {"ash":{"uoName":"Ash","entID":12,"strFrame":"Inn","strPad":"Door","tx":1.5,"ty":-2.25,
                        "intHP":60,"intHPMax":80,"intMP":40,"intState":2,"intLevel":33,"afk":true,
                        "sta":{"$STR":1,"$INT":2,"$WIS":3,"$END":4,"$DEX":5,"$LCK":6,"$ap":7,"$sp":8,
                               "$tcr":0.125,"$scm":1.5,"$tdo":0.25,"$tha":0.375}}}
                """,
        });

        var player = game.Bot().Map.GetPlayer("ASH");

        Assert.NotNull(player);
        Assert.Equal("12: Ash", player.ToString());
        Assert.Equal(("Inn", "Door", 1.5f, -2.25f), (player.Cell, player.Pad, player.X, player.Y));
        Assert.Equal((60, 80, 40, 2, 33), (player.HP, player.MaxHP, player.MP, player.State, player.Level));
        Assert.True(player.AFK);
        var stats = player.Stats;
        Assert.NotNull(stats);
        Assert.Equal((1, 2, 3, 4, 5, 6), (stats.Strength, stats.Intellect, stats.Wisdom, stats.Endurance, stats.Dexterity, stats.Luck));
        Assert.Equal((7, 8), (stats.AttackPower, stats.SpellPower));
        Assert.Equal((0.125f, 1.5f, 0.25f, 0.375f), (stats.CriticalChance, stats.CriticalMultiplier, stats.EvasionChance, stats.Haste));
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Cell_players_keep_tree_order_and_read_fresh_data_in_one_call()
    {
        var answers = new Dictionary<string, JsonNode?>
        {
            ["skua.cellPlayers:"] = """[{"uoName":"Zed","strFrame":"Inn","sta":{"$STR":7}},{"uoName":"Ash","strFrame":"Inn"}]""",
        };
        var game = new Offline(answers);
        var map = game.Bot().Map;

        var players = map.CellPlayers;

        Assert.NotNull(players);
        Assert.Equal(["Zed", "Ash"], players.Select(player => player.Name));
        Assert.Equal(7, players[0].Stats?.Strength);
        Assert.Null(players[1].Stats);
        Assert.Empty(Assert.Single(game.Calls)["args"]!.AsArray());

        answers["skua.cellPlayers:"] = "[]";
        Assert.Empty(map.CellPlayers!);
        Assert.Equal(2, game.Calls.Count);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("null")]
    [InlineData("invalid")]
    [InlineData("""[{"intHP":"invalid"}]""")]
    public void Unavailable_or_invalid_cell_players_return_null(string? reply)
    {
        var game = new Offline((_, _) => reply);

        Assert.Null(game.Bot().Map.CellPlayers);
        Assert.Equal("skua.cellPlayers", Assert.Single(game.Calls)["function"]?.ToString());
    }

    [Fact]
    public void A_failed_cell_player_read_returns_null_without_retrying()
    {
        var game = new Offline((_, _) => throw new MiraException("Offline"));

        Assert.Null(game.Bot().Map.CellPlayers);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void A_null_player_in_the_tree_fails_the_cell_query()
    {
        var game = new Offline((_, _) => "[null]");

        Assert.Throws<NullReferenceException>(() => game.Bot().Map.CellPlayers);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Remaining_reputation_counts_spillover_even_past_the_rank_threshold()
    {
        var faction = JsonConvert.DeserializeObject<Faction>("""
            {"FactionID":27,"sName":" Summit ","iRank":10,"iRep":5100,"iRepToRank":300,"iSpillRep":201}
            """)!;

        Assert.Equal((27, " Summit ", 10, 5100), (faction.ID, faction.Name, faction.Rank, faction.TotalRep));
        Assert.Equal(99, faction.RemainingRep);
        faction.Rep = 302;
        Assert.Equal(-2, faction.RemainingRep);
    }

    [Fact]
    public void Server_flags_round_trip_as_digits_and_ping_stays_local()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:serialCmd.servers"] = """
                [{"sName":"North","sIP":"example.test","iPort":45,"iCount":12,"iMax":100,"bUpg":"0","bOnline":"1",
                  "sLang":"en","iLevel":5,"iChat":2,"Ping":90}]
                """,
        });

        var server = Assert.Single(game.Bot().Servers.ServerList);

        Assert.Equal("North - 12", server.ToString());
        Assert.Equal(("example.test", 45, 100), (server.IP, server.Port, server.MaxPlayers));
        Assert.Equal(("en", 5, 2), (server.Lang, server.Level, server.ChatLevel));
        Assert.True(server.Online);
        Assert.False(server.Upgrade);
        Assert.Equal(-1, server.Ping);
        server.Ping = 30;
        var json = JObject.FromObject(server);
        Assert.Null(json["Ping"]);
        Assert.Equal("1", (string?)json["bOnline"]);
        Assert.Equal("0", (string?)json["bUpg"]);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Servers_compare_by_name_but_hash_the_original_name_and_address()
    {
        var north = new Server { Name = "North", IP = "one.test" };
        var other = new Server { Name = "north", IP = "two.test" };
        Assert.True(north == other);
        Assert.Equal(north, other);
        Assert.Equal(HashCode.Combine("North", "one.test"), north.GetHashCode());
        other.Name = "north ";
        Assert.True(north != other);
        Assert.NotEqual(north, other);

        var unnamed = new Server();
        Assert.False(unnamed.Equals(null));
        Assert.False(unnamed == new Server { Name = "" });
        Assert.True(unnamed == null!);
    }

    [Fact]
    public void Target_lookups_skip_auras_without_a_name()
    {
        const string rows = """[{},{"nam":"Haste"}]""";
        var target = new Offline(answers: new()
        {
            ["skua.targetAuras"] = rows,
            ["skua.GetAuraSnapshots:Target"] = rows,
        }).Bot().Target;

        Assert.Equal("Haste", target.GetAura("haste")?.Name);
        Assert.Equal("Haste", target.GetAuraSnapshot("haste")?.Name);
    }
}
