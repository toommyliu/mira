using System.Text.Json.Nodes;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

public class ReputationTests
{
    [Fact]
    public void Rank_queries_use_the_first_matching_name_or_id_from_one_faction_read()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:world.myAvatar.factions"] = """
                [{"FactionID":8,"sName":"Tide","iRank":3,"iRep":645,"iSpillRep":45,"iRepToRank":100},
                 {"FactionID":9,"sName":"TIDE","iRank":6}]
                """,
        });
        var reputation = game.Bot().Reputation;

        var list = reputation.FactionList;
        Assert.Equal([8, 9], list.Select(faction => faction.ID));
        Assert.Equal("Tide", list[0].Name);
        Assert.Equal(645, list[0].TotalRep);
        Assert.Equal(55, list[0].RemainingRep);
        Assert.Equal(3, reputation.GetRank("tide"));
        Assert.Equal(0, reputation.GetRank(" Tide "));
        Assert.Equal(6, reputation.GetRank(9));
        Assert.True(reputation.HasRank("Tide", 3));
        Assert.False(reputation.HasRank(9, 7));
        Assert.False(reputation.HasRank("Unknown"));
        Assert.Equal(7, game.Calls.Count);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("null")]
    [InlineData("invalid")]
    public void Missing_factions_are_an_empty_list(string? reply)
    {
        var game = new Offline((_, _) => reply);
        var reputation = game.Bot().Reputation;

        Assert.Empty(reputation.FactionList);
        Assert.Equal(0, reputation.GetRank(8));
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void An_unloaded_avatar_has_no_reputation()
    {
        var game = new Offline((_, _) => throw new MiraException("Offline"));
        Assert.False(game.Bot().Reputation.HasRank(9));
        Assert.Single(game.Calls);
    }
}
