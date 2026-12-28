using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;
using Skua.Core.Models.Quests;

namespace Mira.Skua.Tests;

public class InventoryContractTests
{
    [Fact]
    public void Stack_details_use_the_first_match_but_any_matching_stack_can_satisfy_a_request()
    {
        ICheckInventory<ItemBase> stock = new Stock
        {
            Items =
            [
                new() { ID = 2, Name = "Gem", Quantity = 1, MaxStack = 3 },
                new() { ID = 2, Name = "gem", Quantity = 4, MaxStack = 3 },
                new() { ID = 9, Name = "Mage", CategoryString = "Class" },
            ],
        };

        Assert.True(stock.Contains("GEM", 4));
        Assert.False(stock.Contains(" Gem ", 1));
        Assert.False(stock.Contains(2, 5));
        Assert.Equal(1, stock.GetQuantity("gem"));
        Assert.False(stock.IsMaxStack(2));
        Assert.True(stock.Contains(9, 100));
        Assert.False(stock.TryGetItem(3, out var missing));
        Assert.Null(missing);
        Assert.Equal(0, stock.GetQuantity(3));
        Assert.False(stock.IsMaxStack("missing"));
    }

    [Fact]
    public void Group_checks_ignore_case_and_stop_when_the_answer_is_known()
    {
        var game = new Offline(answers: new()
        {
            ["skua.findItemsByName:world.myAvatar.items"] = """[{"ItemID":5,"sName":"Gem","iQty":2}]""",
        });
        var bag = game.Bot().Inventory;

        Assert.True(bag.Contains(needAll: true, quantity: 0, ids: [3, 4]));
        Assert.False(bag.Contains(false, 1, Array.Empty<int>()));
        Assert.True(bag.Contains(true, 1, Array.Empty<string>()));
        Assert.Empty(game.Calls);
        Assert.False(bag.Contains(true, 2, "missing", "Gem"));
        Assert.True(bag.Contains(false, 2, "gem", "missing"));
        Assert.Equal(["missing", "gem"], game.Calls.Select(call => call["args"]?[1]?.ToString()));
    }

    [Fact]
    public void Bulk_deposits_only_move_unequipped_coin_items_and_honor_exact_exclusions()
    {
        var game = new Offline(answers: new()
        {
            ["flash.getGameObject:world.myAvatar.items"] = """
                [
                    null,
                    {"ItemID":1,"sName":"Stone","bCoins":1},
                    {"ItemID":2,"sName":"Gem","bCoins":1,"sType":"Cape"},
                    {"ItemID":3,"sName":"Ring","bCoins":1,"bEquip":1},
                    {"ItemID":4,"sName":"Ink","bCoins":0},
                    {"ItemID":5,"sName":"Treasure Potion","bCoins":1},
                    {"ItemID":6,"sName":"TREASURE POTION","bCoins":1}
                ]
                """,
        });
        var bag = game.Bot().Inventory;

        bag.BankAllCoinItems();
        bag.BankAllCoinItems(excludeNames: ["stone", "Gem"]);
        bag.BankAllCoinItems(excludeIds: [1]);
        bag.BankAllCoinItems(filterOut: [ItemCategory.Cape]);
        bag.BankAllCoinItems(predicate: item => item.ID != 1);

        var deposits = game.Calls.Where(call => call["op"]?.ToString() == "deposit");
        Assert.Equal([1, 2, 1, 2, 1, 2], deposits.Select(call => call["query"]!["itemId"]!.GetValue<int>()));
        Assert.Equal(11, game.Calls.Count);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Withdrawing_by_item_id_or_name_reports_the_transfer_result(bool moved)
    {
        const string ink = """[{"ItemID":7,"sName":"Ink"}]""";
        var game = new Offline(answers: new()
        {
            ["skua.findItemsById:world.bankinfo.items"] = ink,
            ["skua.findItemsByName:world.bankinfo.items"] = ink,
            ["bank.withdraw"] = moved,
        });
        var bank = game.Bot().Bank;

        Assert.Equal(moved, bank.ToInventory(new InventoryItem { ID = 7, Name = "Ink" }));
        Assert.Equal(moved, bank.ToInventory(7));
        Assert.Equal(moved, bank.ToInventory("Ink"));
        Assert.Equal(3, game.Calls.Count(call => call["op"]?.ToString() == "withdraw"));
    }

    [Fact]
    public void Bulk_equipment_resolves_names_before_invoking_the_id_overload()
    {
        var gear = new Gear();
        ICanEquip bag = gear;
        bag.EquipItems("Ink", "missing", "Ink");
        Assert.Equal([7, 7], gear.Equipped);
    }

    [Fact]
    public void Bank_helpers_check_the_current_session_after_a_server_change()
    {
        var loaded = false;
        var game = new Offline((key, _) => key switch
        {
            "player.state" => "idle",
            "auth.loggedIn" => true,
            "bank.load" => loaded = true,
            "bank.withdraw" => true,
            "flash.getGameObject:world.bankinfo.items" or "skua.findItemsById:world.bankinfo.items" when loaded =>
                """[{"ItemID":7,"sName":"XP Boost","sType":"ServerUse","sLink":"xpboost::20","iQty":1}]""",
            _ => "[]",
        });
        var bot = game.Bot();
        bot.Options.MaximumTries = 1;
        bot.Options.ActionDelay = 0;
        bot.Bank.Load();
        loaded = false;
        Assert.True(bot.Bank.EnsureToInventory(7));
        loaded = false;
        Assert.Equal(7, bot.Boosts.GetBoostID(BoostType.Experience));
        Assert.Equal(3, game.Calls.Count(call => call["op"]?.ToString() == "load"));
    }

    [Fact]
    public void Equipment_and_withdrawals_skip_missing_items_and_preserve_request_order()
    {
        var game = new Offline(answers: new()
        {
            ["skua.findItemsByName:world.myAvatar.items"] = """[{"ItemID":6,"sName":"Orb","bEquip":1}]""",
            ["skua.findItemsById:world.bankinfo.items"] = """[{"ItemID":7,"sName":"Ink"}]""",
        });
        var bot = game.Bot();

        Assert.True(bot.Inventory.IsEquipped("Orb"));
        bot.Inventory.EquipItems("Orb", "missing");
        bot.Inventory.EquipUsableItem("Orb");
        bot.Inventory.EquipItems(8, 9);
        bot.Bank.ToInventory(7, 8, 7);
        Assert.False(bot.Bank.ToInventory(7));

        var actions = game.Calls.Where(call => call["query"] is not null);
        Assert.Equal(["inventory.equip", "inventory.equip", "inventory.equip", "inventory.equip",
            "bank.withdraw", "bank.withdraw", "bank.withdraw"], actions.Select(call => $"{call["domain"]}.{call["op"]}"));
        Assert.Equal([6, 6, 8, 9, 7, 7, 7], actions.Select(call => call["query"]!["itemId"]!.GetValue<int>()));
    }

    [Fact]
    public void A_wildcard_matches_any_drop_in_a_single_read()
    {
        var present = true;
        var game = new Offline((key, request) =>
        {
            Assert.Equal("drops.contains", key);
            Assert.Null(request["query"]);
            return present;
        });
        var drops = game.Bot().Drops;
        Assert.True(drops.Exists("*"));
        Assert.Single(game.Calls);
        present = false;
        Assert.False(drops.Exists("*"));
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void Coin_pickup_uses_the_drop_names_and_fast_pickup_keeps_duplicates()
    {
        var game = new Offline(answers: new()
        {
            ["drops.contains"] = true,
            ["drops.items"] = JsonNode.Parse("""
                [{"itemId":2,"name":" Gem ","coins":true},{"itemId":3,"name":"Ink","coins":false}]
                """),
        });
        var drops = game.Bot().Drops;

        Assert.True(drops.Exists("GEM"));
        Assert.False(drops.Exists(" Gem "));
        Assert.True(drops.Exists(3));
        drops.PickupACItems();
        drops.PickupFast("Ink", "Ink");
        drops.PickupFast(4, 5);

        var pickups = game.Calls.Where(call => call["op"]?.ToString() == "accept");
        Assert.Equal(["Gem", "Ink", "Ink", "4", "5"], pickups.Select(call =>
            call["query"] is JsonObject query ? query["itemId"]?.ToString() : call["query"]?.ToString()));
        Assert.Equal(8, game.Calls.Count);
    }

    [Fact]
    public void Selecting_boosts_and_refreshing_their_ids_are_independent()
    {
        var game = new Offline(answers: new()
        {
            ["auth.loggedIn"] = true,
            ["flash.getGameObject:world.myAvatar.items"] = """
                [
                    {"ItemID":7,"sType":"ServerUse","sLink":"gboost"},
                    {"ItemID":8,"sType":"ServerUse","sLink":"xpboost"},
                    {"ItemID":9,"sType":"ServerUse","sLink":"cpboost"}
                ]
                """,
        });
        var boosts = game.Bot().Boosts;

        boosts.ReputationBoostID = 12;
        Assert.False(boosts.UsingBoosts);
        boosts.UseReputationBoost = true;
        boosts.SetAllBoostsIDs(searchBank: false);

        Assert.True(boosts.UsingBoosts);
        Assert.False(boosts.Enabled);
        Assert.Equal((7, 8, 9, 0), (boosts.GoldBoostID, boosts.ExperienceBoostID, boosts.ClassBoostID, boosts.ReputationBoostID));
        Assert.Equal(8, game.Calls.Count);
        Assert.DoesNotContain(game.Calls, call => call["domain"]?.ToString() == "bank");
    }

    [Fact]
    public void Shop_purchases_forward_the_listing_id_and_omit_unspecified_quantities()
    {
        var game = new Offline();
        var shop = game.Bot().Shops;

        shop.LoadAndBuyItem(shopId: 5, name: "Gem");
        shop.LoadAndBuyItem(shopId: 6, itemId: 7, shopItemId: 8, quantity: 4);

        var calls = game.Calls.ToArray();
        Assert.Equal(["load", "buy", "load", "buy"], calls.Select(call => call["op"]?.ToString()));
        Assert.Equal(5, calls[0]["shopId"]?.GetValue<int>());
        Assert.Equal("Gem", calls[1]["query"]?.ToString());
        Assert.False(calls[1].ContainsKey("quantity"));
        Assert.Equal(6, calls[2]["shopId"]?.GetValue<int>());
        Assert.Equal(8, calls[3]["query"]?["shopItemId"]?.GetValue<int>());
        Assert.Equal(4, calls[3]["quantity"]?.GetValue<int>());
    }

    [Fact]
    public void Selling_a_stack_omits_quantity_and_selling_part_of_it_sends_the_count()
    {
        var game = new Offline(answers: new()
        {
            ["skua.findItemsById:world.myAvatar.items"] = """[{"ItemID":7,"sName":"Gem","iQty":4}]""",
        });
        var shop = game.Bot().Shops;
        shop.SellItem(7);
        shop.SellItem(7, 2);

        var sales = game.Calls.Where(call => (string?)call["op"] == "sell").ToArray();
        Assert.Equal(2, sales.Length);
        Assert.False(sales[0].ContainsKey("quantity"));
        Assert.Equal(2, (int?)sales[1]["quantity"]);
    }

    [Fact]
    public void Quest_cache_edits_remain_visible_and_unavailable_cache_operations_throw()
    {
        var quests = Offline.Bot().Quests;
        quests.Cached = [new QuestData { ID = 4 }];
        quests.CachedDictionary[4].Name = "Trial";
        Assert.Equal("Trial", Assert.Single(quests.Cached).Name);
        Assert.Throws<NotSupportedException>(() => quests.LoadCachedQuests());
        Assert.Throws<NotSupportedException>(() => quests.GetCachedQuests(ids: [4]));
        Assert.Throws<NotSupportedException>(() => quests.GetCachedQuests(start: 0, count: 1));
    }

    [Fact]
    public void Cancellation_during_a_batch_prevents_later_pickups()
    {
        MiraBot? bot = null;
        var game = new Offline((_, _) =>
        {
            bot!.Stop();
            return null;
        });
        bot = game.Bot();

        Assert.ThrowsAny<OperationCanceledException>(() => bot.Drops.PickupFast(7, 8));
        Assert.Equal(7, Assert.Single(game.Calls)["query"]?["itemId"]?.GetValue<int>());
    }

    private sealed class Stock : ICheckInventory<ItemBase>
    {
        public required List<ItemBase> Items { get; init; }
    }

    private sealed class Gear : ICanEquip
    {
        public List<InventoryItem> Items { get; } = [new() { ID = 7, Name = "Ink" }];
        public List<int> Equipped { get; } = [];
        public void EquipItem(int id) => Equipped.Add(id);
        public void EquipItem(string name) => throw new InvalidOperationException(name);
        public int Slots => 1;
        public int UsedSlots => Items.Count;
        public bool ToBank(InventoryItem item) => throw new NotSupportedException();
        public bool EnsureToBank(string name) => throw new NotSupportedException();
        public bool EnsureToBank(int id) => throw new NotSupportedException();
        public void EquipUsableItem(InventoryItem? item) => throw new NotSupportedException();
    }
}
