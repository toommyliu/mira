using System.Text.Json.Nodes;
using Skua.Core.Models.Items;

namespace Mira.Skua.Tests;

public class InventoryHelperTests
{
    private const string Temp = "world.myAvatar.tempitems";
    private const string House = "world.myAvatar.houseitems";
    private const string Bag = "world.myAvatar.items";
    private const string Bank = "world.bankinfo.items";

    private static Offline Stock(string temp = "[]", string bag = "[]", string bank = "[]", string house = "[]") =>
        new((_, request) => request["args"]?[0]?.ToString() switch
        {
            Temp => temp,
            House => house,
            Bag => bag,
            Bank => bank,
            _ => null,
        });

    private const string Gold = """[{"ItemID":7,"sName":"Gold","iQty":2}]""";

    [Fact]
    public void Id_checks_only_request_matching_rows_and_reuse_the_bank_reply()
    {
        var game = Stock(bank: Gold);
        var bot = game.Bot();
        Assert.True(bot.InvHelper.Check(7, 2, moveToInventory: false));
        Assert.False(bot.House.Contains(7));
        Assert.Equal([Temp, Bag, Bank, House], game.Calls.Select(call => call["args"]?[0]?.ToString()));
        Assert.All(game.Calls, call =>
        {
            Assert.Equal("skua.findItemsById", call["function"]?.ToString());
            Assert.Equal(7, call["args"]?[1]?.GetValue<int>());
        });
    }

    [Fact]
    public void Temporary_and_house_items_keep_their_flags_and_match_trimmed_names_without_case()
    {
        var game = Stock(
            temp: """[{"ItemID":4,"sName":" Orb ","iQty":3,"iStk":3,"bTemp":1,"bUpg":1}]""",
            house: """[{"ItemID":9,"CharItemID":31,"sName":" Chair ","iQty":1,"bHouse":1,"bEquip":1,"bCoins":1}]""");
        var bot = game.Bot();

        var orb = Assert.IsType<ItemBase>(bot.TempInv.GetItem(4));
        Assert.True(orb.Temp && orb.Upgrade);
        Assert.True(bot.TempInv.IsMaxStack("ORB"));
        Assert.False(bot.TempInv.Contains(" Orb "));
        Assert.False(bot.TempInv.Contains(4, 4));
        var chair = Assert.Single(bot.House.Items);
        Assert.Equal(31, chair.CharItemID);
        Assert.True(chair.House && chair.Coins);
        Assert.True(bot.House.IsEquipped(9));
        Assert.True(bot.House.IsEquipped("chair"));
        Assert.Null(bot.House.GetItem("Chai"));
        Assert.Equal(8, game.Calls.Count);
    }

    [Fact]
    public void Single_checks_stop_at_the_first_sufficient_location_and_only_require_one_house_item()
    {
        var game = Stock(temp: Gold, bag: Gold, bank: Gold, house: Gold);
        var bot = game.Bot();
        Assert.True(bot.InvHelper.Check("missing", 0));
        Assert.Empty(game.Calls);
        Assert.True(bot.InvHelper.Check("gold", 2));
        Assert.Equal(Temp, Assert.Single(game.Calls)["args"]?[0]?.ToString());

        game = Stock(bag: Gold, bank: Gold);
        Assert.True(game.Bot().InvHelper.Check(7, 2));
        Assert.Equal(2, game.Calls.Count);

        game = Stock(bag: Gold, bank: Gold, house: Gold);
        Assert.True(game.Bot().InvHelper.Check(7, 5, moveToInventory: false));
        Assert.Equal(House, game.Calls.Last()["args"]?[0]?.ToString());
        Assert.DoesNotContain(game.Calls, call => call["domain"]?.ToString() == "bank");
        Assert.False(Stock(bag: Gold, bank: Gold).Bot().InvHelper.Check("Gold", 3, false));
    }

    [Fact]
    public void Checking_a_banked_item_with_move_enabled_reads_the_result_even_if_the_request_fails()
    {
        var moved = false;
        var game = new Offline((key, request) =>
        {
            if (key == "bank.withdraw")
            {
                moved = true;
                return false;
            }
            return request["args"]?[0]?.ToString() switch
            {
                Bank => Gold,
                Bag when moved => """[{"ItemID":7,"sName":"Gold","iQty":3}]""",
                _ => "[]",
            };
        });

        Assert.True(game.Bot().InvHelper.Check("Gold", 3));
        Assert.Equal(5, game.Calls.Count);
        var transfer = Assert.Single(game.Calls, call => call["op"]?.ToString() == "withdraw");
        Assert.Equal(7, transfer["query"]?["itemId"]?.GetValue<int>());
        Assert.False(Stock(bank: Gold).Bot().InvHelper.Check(7));
        Assert.True(Stock(bank: Gold).Bot().InvHelper.Check(7, 2, false));
    }

    [Fact]
    public void Bulk_checks_take_one_snapshot_per_store_and_move_only_needed_bank_items_in_request_order()
    {
        var game = Stock(
            temp: """[{"ItemID":1,"sName":"Ore","iQty":2}]""",
            bag: Gold,
            bank: """[{"ItemID":7,"sName":"Gold","iQty":4},{"ItemID":8,"sName":"Tin","iQty":3},{"ItemID":9,"sName":"Gem","iQty":2}]""",
            house: """[{"ItemID":4,"sName":"Chair","iQty":2}]""");
        var bot = game.Bot();
        bot.Bank.Loaded = true;
        Assert.True(bot.InvHelper.HasAll([1, 7, 9, 8, 4], 2));
        Assert.Equal("load", game.Calls.First()["op"]?.ToString());
        Assert.Equal(7, game.Calls.Count);
        Assert.Equal([9, 8], game.Calls.Where(call => call["op"]?.ToString() == "withdraw")
            .Select(call => call["query"]!["itemId"]!.GetValue<int>()));

        game.Calls.Clear();
        Assert.True(bot.InvHelper.HasAny(["gold", "Tin", "Gem"], 2, moveToInventory: false));
        Assert.Equal(5, game.Calls.Count);
        Assert.False(bot.InvHelper.HasAll(["gold"]));
        Assert.False(bot.InvHelper.HasAny([7], 5));
    }

    [Fact]
    public void Withdrawals_cannot_change_which_items_a_bulk_check_requires()
    {
        var game = Stock(bank: Gold);
        var requested = new[] { 7, 99 }.TakeWhile(_ => !game.Calls.Any(call => call["op"]?.ToString() == "withdraw"));

        Assert.False(game.Bot().InvHelper.HasAll(requested));
        Assert.Single(game.Calls, call => call["op"]?.ToString() == "withdraw");
    }

    [Fact]
    public void Invalid_requests_fail_before_any_inventory_access()
    {
        var game = Stock(bank: Gold);
        var helper = game.Bot().InvHelper;
        var ids = new[] { "7", "bad" }.Select(int.Parse);

        Assert.Throws<FormatException>(() => helper.HasAny(ids));
        Assert.Throws<FormatException>(() => helper.HasAll(ids));
        Assert.Empty(game.Calls);
    }

    [Theory]
    [InlineData("42")]
    [InlineData("\"2026-01-01T00:00:00Z\"")]
    public void An_unreadable_name_is_an_empty_avatar_lookup_even_when_the_id_matches(string name)
    {
        var rows = $$"""[{"ItemID":7,"sName":{{name}},"iQty":2}]""";
        var bot = Stock(temp: rows, house: rows).Bot();

        Assert.False(bot.TempInv.Contains(7));
        Assert.Equal(0, bot.House.GetQuantity(7));
    }

    [Fact]
    public void Empty_groups_succeed_without_loading_and_individual_stacks_are_not_combined()
    {
        var game = Stock(house: Gold, bank: Gold);
        var helper = game.Bot().InvHelper;
        Assert.True(helper.HasAll(Array.Empty<string>()));
        Assert.True(helper.HasAny(Array.Empty<int>()));
        Assert.Empty(game.Calls);
        Assert.False(helper.HasAll(["Gold"], 3));
        Assert.False(helper.HasAny([99], 0));
        Assert.True(helper.HasAny([7, 7]));
        Assert.Single(game.Calls, call => call["op"]?.ToString() == "withdraw");
    }

    [Fact]
    public void Class_quantity_rules_apply_to_contains_but_bulk_checks_count_actual_units()
    {
        var bot = Stock(temp: """[{"ItemID":8,"sName":"Mage","iQty":0,"sType":"Class"}]""").Bot();
        Assert.True(bot.InvHelper.Check(8, 10));
        Assert.False(bot.InvHelper.HasAny(["Mage"], 10));
    }

    [Theory]
    [InlineData("null")]
    [InlineData("[]")]
    [InlineData("invalid")]
    public void Missing_or_invalid_lists_are_empty(string response)
    {
        var bot = Stock(temp: response, house: response).Bot();
        Assert.Empty(bot.TempInv.Items);
        Assert.Null(bot.TempInv.GetItem(1));
        Assert.Equal(0, bot.House.GetQuantity("Gold"));
        Assert.False(bot.House.EnsureToBank(1));
    }
}
