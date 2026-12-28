using System.Globalization;
using System.Text.Json.Nodes;
using CommunityToolkit.Mvvm.Messaging;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;
using Newtonsoft.Json.Linq;
using Skua.Core.Messaging;
using Skua.Core.Models.Items;

namespace Mira.Skua.Tests;

public class EventsTests
{
    [Fact]
    public void A_string_packet_does_not_stop_later_commands_from_arriving()
    {
        var bot = Offline.Bot();

        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"str","dataObj":["chatm","hi"]}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"buyItem","bitSuccess":1,"CharItemID":7}}}"""));

        Assert.True(bot.Wait.ForItemBuy(1));
    }

    private static void Counter(MiraBot bot, int version, bool faded) =>
        Runner.Deliver(bot, (Flash)bot.Flash, new JsonObject {
            ["event"] = "counterAttack", ["version"] = version, ["faded"] = faded
        });

    [Fact]
    public void Watching_counters_does_not_change_combat_or_release_a_manual_pause()
    {
        var game = new Offline();
        var bot = game.Bot();
        var fades = new List<bool>();
        bot.Events.CounterAttack += fades.Add;
        var subscription = Assert.Single(game.Calls);
        Assert.Equal("counters", (string?)subscription["op"]);
        var version = (int)subscription["version"]!;

        Counter(bot, version, true);
        Counter(bot, version, false);
        Assert.False(bot.Combat.StopAttacking);
        Assert.Single(game.Calls);
        bot.Combat.EnableCounterHandler = true;
        Assert.True(bot.Combat.StopAttacking);
        Assert.False(bot.Combat.Attack("*"));
        Assert.False(bot.Skills.UseSkill(2));
        Assert.Equal(["counters", "counters", "stopForCounter"], game.Calls.Select(call => (string?)call["op"]));
        Assert.False((bool)subscription["protect"]!);
        Assert.True((bool)game.Calls.ElementAt(1)["protect"]!);

        bot.Combat.StopAttacking = true;
        Counter(bot, version, true);
        Assert.True(bot.Combat.StopAttacking);
        Assert.Equal([false, true], fades);
        bot.Events.CounterAttack -= fades.Add;
        bot.Combat.StopAttacking = false;
        Counter(bot, version, false);
        Assert.True(bot.Combat.StopAttacking);
        bot.Combat.EnableCounterHandler = false;
        Assert.False(bot.Combat.StopAttacking);
        Assert.Null(game.Calls.Last()["version"]);
        Assert.Equal([false, true], fades);
    }

    [Fact]
    public void Cleared_counter_events_cannot_reach_a_later_subscription()
    {
        var game = new Offline();
        var bot = game.Bot();
        var fades = new List<bool>();
        bot.Events.CounterAttack += fades.Add;
        var previous = (int)Assert.Single(game.Calls)["version"]!;
        bot.Events.ClearHandlers();
        Assert.Null(game.Calls.Last()["version"]);
        bot.Events.CounterAttack += fades.Add;
        var current = (int)game.Calls.Last()["version"]!;

        Counter(bot, previous, false);
        Assert.Empty(fades);
        Counter(bot, current, false);
        Counter(bot, current, true);
        Assert.Equal([false, true], fades);
    }

    [Fact]
    public void A_lost_fade_can_be_recovered_from_the_next_counter_snapshot()
    {
        var game = new Offline();
        var bot = game.Bot();
        bot.Combat.EnableCounterHandler = true;
        var previous = (int)Assert.Single(game.Calls)["version"]!;
        Counter(bot, previous, false);
        Assert.True(bot.Combat.StopAttacking);

        bot.EventSource.Counters.Resync();
        var current = (int)game.Calls.Last()["version"]!;
        Counter(bot, previous, true);
        Assert.True(bot.Combat.StopAttacking);
        Counter(bot, current, true);
        Assert.False(bot.Combat.StopAttacking);
    }

    [Fact]
    public void Game_packets_raise_the_events_scripts_subscribe_to()
    {
        var bot = Offline.Bot(new Dictionary<string, JsonNode?> { ["flash.getGameObjectS:loginInfo.strUsername"] = "\"Hero\"" });
        var maps = new List<string>();
        var kills = new List<int>();
        var afk = 0;
        bot.Events.MapChanged += maps.Add;
        bot.Events.MonsterKilled += kills.Add;
        bot.Events.PlayerAFK += () => afk++;

        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"moveToArea","strMapName":"battleon"}}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"addGoldExp","typ":"m","id":4}}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"addGoldExp","typ":"q","id":9}}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"str","dataObj":["uotls","-1","someone","afk:true"]}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"str","dataObj":["uotls","-1","hero","afk:true"]}}"""));

        Assert.Equal(["battleon"], maps);
        Assert.Equal([4], kills);
        Assert.Equal(1, afk);
    }

    [Fact]
    public void Only_the_players_own_death_releases_a_script_pause_without_a_skill_timer()
    {
        var game = new Offline(new Dictionary<string, JsonNode?> { ["flash.getGameObjectS:loginInfo.strUsername"] = "\"Hero\"" });
        var bot = game.Bot();
        bot.Combat.StopAttacking = true;

        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"ct","p":{"hero":{"intHP":5}}}}}"""));
        Assert.Empty(game.Calls);
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"ct","p":{"other":{"intHP":0}}}}}"""));
        Assert.True(bot.Combat.StopAttacking);
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"ct","p":{"other":{"intHP":0},"hero":{"intHP":0}}}}}"""));
        Assert.False(bot.Combat.StopAttacking);
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void Player_death_matches_the_packet_key_in_any_culture()
    {
        var previous = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("tr-TR");
            var bot = Offline.Bot(new Dictionary<string, JsonNode?> { ["flash.getGameObjectS:loginInfo.strUsername"] = "\"IceMage\"" });
            var deaths = 0;
            bot.Events.PlayerDeath += () => deaths++;

            bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"ct","p":{"icemage":{"intHP":0}}}}}"""));

            Assert.Equal(1, deaths);
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    [Fact]
    public void Every_item_in_a_drop_packet_raises_its_own_event()
    {
        var bot = Offline.Bot();
        var dropped = new List<string>();
        bot.Events.ItemDropped += (item, _, _) => dropped.Add(item.Name);

        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"dropItem","items":{"1":{"ItemID":1,"sName":"Gem"},"2":{"ItemID":2,"sName":"Ore"}}}}}"""));

        Assert.Equal(["Gem", "Ore"], dropped);
    }

    [Fact]
    public void An_expired_offer_keeps_its_id_without_reusing_a_drop_name_from_the_previous_map()
    {
        var game = new Offline((_, _) => throw new MiraException("Offer expired"));
        var bot = game.Bot();
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"monsterDrops","items":{"14":{"sName":"Hide"}}}}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"moveToArea","strMapName":"farm"}}}"""));
        var order = new List<string>();
        bot.EventSource.Loot += (item, _, _) => order.Add($"loot {item.ID}");
        bot.Events.ItemDropped += (item, _, _) => order.Add($"{item.ID}={item.Name}");
        bot.Events.ExtensionPacketReceived += _ => order.Add("packet");
        var packet = JObject.Parse("""
            {"params":{"type":"json","dataObj":{"cmd":"dropItem","items":{
                "14":{"ItemID":null,"iQty":3},"ignored":{},"0":{"sName":"Invalid"},"7":{"ItemID":"19","sName":"Ore"}
            }}}}
            """);
        var original = packet.DeepClone();

        bot.EventSource.Extension(packet);

        Assert.Equal(["loot 14", "14=", "loot 19", "19=Ore", "packet"], order);
        Assert.True(JToken.DeepEquals(original, packet));
        Assert.Equal(14, (int)Assert.Single(game.Calls)["query"]!["itemId"]!);
    }

    [Fact]
    public void Stopping_during_a_sparse_drop_lookup_unwinds_before_notifying_listeners()
    {
        var game = new Offline();
        var bot = game.Bot();
        game.BeforeReply = (key, token) =>
        {
            if (key == "drops.item")
            {
                bot.Stop();
                token.ThrowIfCancellationRequested();
            }
        };
        var delivered = new List<string>();
        bot.EventSource.Loot += (_, _, _) => delivered.Add("loot");
        bot.Events.ItemDropped += (_, _, _) => delivered.Add("drop");
        bot.Events.ExtensionPacketReceived += _ => delivered.Add("packet");
        var packet = JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"dropItem","items":{"14":{"iQty":3},"19":{"sName":"Ore"}}}}}""");

        Assert.ThrowsAny<OperationCanceledException>(() => bot.EventSource.Extension(packet));

        Assert.Empty(delivered);
        Assert.Equal(14, (int)Assert.Single(game.Calls)["query"]!["itemId"]!);
    }

    [Fact]
    public void Additions_read_each_id_once_after_the_previous_callback()
    {
        var received = new List<(ItemBase Item, int Count)>();
        var game = new Offline((key, _) => key switch
        {
            "skua.findAddedItem:1" => """{"inventory":[{"ItemID":1,"CharItemID":7},{"ItemID":1,"CharItemID":8}]}""",
            "skua.findAddedItem:2" when received.Count == 1 => """{"temporary":[{"ItemID":2,"CharItemID":null}]}""",
            "skua.findAddedItem:3" when received.Count == 2 => """{"bank":[{"ItemID":3,"iQty":4}]}""",
            _ => """{"bank":[]}""",
        });
        var bot = game.Bot();
        var invalidations = 0;
        bot.EventSource.UnresolvedAdditions += () => invalidations++;
        bot.Events.ItemDropped += (item, added, count) => { if (added) received.Add((item, count)); };
        bot.Events.ItemAddedToBank += (item, count) => received.Add((item, count));

        bot.EventSource.Extension(JObject.Parse("""
            {"params":{"type":"json","dataObj":{"cmd":"addItems","items":{
                "1":{"iQtyNow":9,"sName":" Gem "},"2":{"iQtyNow":"2"},"3":{},"4":{},"ignored":{}
            }}}}
            """));

        Assert.Equal([(1, 9), (2, 2), (3, 4)], received.Select(row => (row.Item.ID, row.Count)));
        Assert.Equal("Gem", received[0].Item.Name);
        Assert.Equal(7, Assert.IsType<InventoryItem>(received[0].Item).CharItemID);
        Assert.IsType<ItemBase>(received[1].Item);
        Assert.IsType<InventoryItem>(received[2].Item);
        Assert.Equal(1, invalidations);
        Assert.Equal([1, 2, 3, 4], game.Calls.Select(call => (int)call["args"]![0]!));
    }

    [Fact]
    public void A_banked_award_cannot_finish_farming_the_same_item_in_the_bag()
    {
        var bankAward = false;
        var bagAward = false;
        var game = new Offline((key, _) => key switch
        {
            "skua.hasItem:Gem" => false,
            "skua.findAddedItem:7" => bagAward
                ? """{"inventory":[{"ItemID":7,"CharItemID":51,"sName":"Gem","iQty":2},{"ItemID":7,"CharItemID":54,"sName":"Gem","iQty":4}]}"""
                : """{"inventory":[{"ItemID":7,"CharItemID":51,"sName":"Gem","iQty":2}]}""",
            "skua.findItemsById:world.bankinfo.items" => """
                [{"ItemID":7,"CharItemID":52,"sName":"Gem","iQty":8},{"ItemID":7,"CharItemID":53,"sName":"Gem","iQty":12}]
                """,
            "skua.getMonsters:" when !bagAward => "[]",
            _ => throw new InvalidOperationException(key),
        });
        var bot = game.Bot();
        var banked = new List<(ItemBase Item, int Count)>();
        var held = new List<(ItemBase Item, int Count)>();
        bot.Events.ItemAddedToBank += (item, count) => banked.Add((item, count));
        bot.Events.ItemDropped += (item, _, count) => held.Add((item, count));
        game.BeforeReply = (key, _) =>
        {
            if (key == "skua.hasItem:Gem" && !bankAward)
            {
                bankAward = true;
                bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"addItems","items":{"7":{"bBank":"1","CharItemID":"53","iQtyNow":12}}}}}"""));
            }
            if (key == "skua.getMonsters:")
            {
                bagAward = true;
                bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"addItems","items":{"7":{"CharItemID":54,"iQtyNow":4}}}}}"""));
            }
        };

        bot.Hunt.ForItem("Bat", "Gem", 4);

        var award = Assert.Single(banked);
        Assert.Equal(53, Assert.IsType<InventoryItem>(award.Item).CharItemID);
        Assert.Equal(12, award.Count);
        var collected = Assert.Single(held);
        Assert.Equal(54, Assert.IsType<InventoryItem>(collected.Item).CharItemID);
        Assert.Equal(4, collected.Count);
        Assert.Equal(["skua.hasItem", "skua.findItemsById", "skua.getMonsters", "skua.findAddedItem"],
            game.Calls.Select(call => (string?)call["function"]));
        Assert.Equal("""["world.bankinfo.items",7]""", game.Calls.ElementAt(1)["args"]!.ToJsonString());
    }

    [Theory]
    [InlineData("[]")]
    [InlineData("""[{"ItemID":7,"CharItemID":52,"sName":"Gem","iQty":8}]""")]
    public void Unresolved_bank_awards_never_report_a_count_for_a_different_stack(string bank)
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.findAddedItem:7"] = """{"inventory":[{"ItemID":7,"CharItemID":51,"sName":"Gem","iQty":2}]}""",
            ["skua.findItemsById:world.bankinfo.items"] = bank,
        });
        var bot = game.Bot();
        var counts = new List<int>();
        var invalidations = 0;
        bot.EventSource.Loot += (_, _, count) => counts.Add(count);
        bot.Events.ItemAddedToBank += (_, count) => counts.Add(count);
        bot.EventSource.UnresolvedAdditions += () => invalidations++;

        bot.EventSource.Extension(JObject.Parse("""
            {"params":{"type":"json","dataObj":{"cmd":"addItems","items":[
                {"ItemID":7,"bBank":true,"CharItemID":53,"iQtyNow":12},
                {"ItemID":7,"CharItemID":53,"iQtyNow":13},
                {"ItemID":7,"CharItemID":"invalid","iQtyNow":14}
            ]}}}
            """));

        Assert.Empty(counts);
        Assert.Equal(1, invalidations);
        Assert.Equal(["skua.findItemsById", "skua.findAddedItem", "skua.findItemsById"],
            game.Calls.Select(call => (string?)call["function"]));
    }

    [Fact]
    public void An_addition_reaches_the_messenger_without_script_or_loot_handlers()
    {
        var bot = Offline.Bot(new Dictionary<string, JsonNode?>
        {
            ["skua.findAddedItem:48012"] = """{"temporary":[{"ItemID":48012,"bTemp":1}]}""",
        });
        var messenger = StrongReferenceMessenger.Default;
        var messages = new List<ItemDroppedMessage>();
        messenger.Register<ItemDroppedMessage, int>(messages, (int)MessageChannels.GameEvents,
            (_, message) => { if (message.Item.ID == 48012) messages.Add(message); });
        try
        {
            bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"addItems","items":{"48012":{"iQtyNow":0}}}}}"""));
        }
        finally
        {
            messenger.UnregisterAll(messages);
        }

        var message = Assert.Single(messages);
        Assert.True(message.Item.Temp);
        Assert.True(message.AddedToInv);
        Assert.Equal(0, message.QuantityNow);
    }

    [Fact]
    public void Failed_and_malformed_additions_still_check_later_containers_and_invalidate_once()
    {
        const string malformed = """[{"ItemID":2},{"ItemID":2,"EnhPatternID":null}]""";
        var game = new Offline((key, _) => key switch
        {
            "skua.findAddedItem:1" => throw new MiraException("Offline"),
            "skua.findAddedItem:2" => $$"""{"inventory":{{malformed}}}""",
            "skua.findItemsById:world.myAvatar.items" => """[{"ItemID":1,"sName":"Unexpected retry"}]""",
            "skua.findItemsById:world.myAvatar.tempitems" => """[{"ItemID":2,"sName":"Gem"}]""",
            "skua.findItemsById:world.bankinfo.items" => """[{"ItemID":1,"sName":5}]""",
            "skua.findAddedItem:3" => """{"inventory":[{"ItemID":3}]}""",
            _ => null,
        });
        var bot = game.Bot();
        var loot = new List<ItemBase>();
        var invalidations = 0;
        bot.EventSource.Loot += (item, _, _) => loot.Add(item);
        bot.EventSource.UnresolvedAdditions += () => invalidations++;

        bot.EventSource.Extension(JObject.Parse("""
            {"params":{"type":"json","dataObj":{"cmd":"addItems","items":{
                "1":{"iQtyNow":1},"2":{"iQtyNow":2},"3":{"iQtyNow":-1}
            }}}}
            """));

        Assert.Equal("Gem", Assert.IsType<ItemBase>(Assert.Single(loot)).Name);
        Assert.Equal(1, invalidations);
        Assert.Equal(6, game.Calls.Count);
    }

    [Fact]
    public void Only_successful_bank_pickups_reach_bank_listeners()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.findItemsById:world.bankinfo.items"] = """[{"ItemID":2,"sName":"Gem","iQty":4}]""",
        });
        var bot = game.Bot();
        var banked = new List<(string, int)>();
        bot.Events.ItemAddedToBank += (item, count) => banked.Add((item.Name, count));

        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"getDrop","ItemID":2,"bSuccess":0,"bBank":true}}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"getDrop","ItemID":2,"bSuccess":1}}}"""));
        bot.EventSource.Extension(JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"getDrop","ItemID":"2","bSuccess":1,"bBank":"1","iQtyNow":4}}}"""));

        Assert.Equal([("Gem", 4)], banked);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void A_sent_packet_reaches_scripts_without_the_debug_length()
    {
        var bot = Offline.Bot();
        var cells = new List<(string Cell, string Pad)>();
        var packets = new List<string>();
        bot.Events.CellChanged += (_, cell, pad) => cells.Add((cell, pad));
        bot.Flash.FlashCall += (function, args) => { if (function == "packet") packets.Add((string)args[0]); };
        void Send(string line) => Runner.Deliver(bot, (Flash)bot.Flash, new JsonObject { ["event"] = "smartFoxDebug", ["line"] = line });

        Send("[Sending - STR]: %xt%zm%moveToCell%1%Enter%Spawn%, (len: 33)");
        Send("[Sending - STR]: %xt%zm%moveToCell%1%Enter%, (len: 27)");

        Assert.Equal([("Enter", "Spawn")], cells);
        Assert.Equal(["%xt%zm%moveToCell%1%Enter%Spawn%", "%xt%zm%moveToCell%1%Enter%"], packets);
    }

    [Fact]
    public void A_malformed_sent_packet_raises_nothing()
    {
        var bot = Offline.Bot();
        var accepted = 0;
        bot.Events.QuestAccepted += _ => accepted++;

        bot.EventSource.Sent("%xt%zm%acceptQuest%1%abc%");
        bot.EventSource.Sent("%xt%zm%acceptQuest%1%%42%");
        bot.EventSource.Sent("%xt%zm%acceptQuest%1%42%");

        Assert.Equal(1, accepted);
    }

    [Fact]
    public void An_afk_packet_reads_the_name_only_for_listeners_and_survives_a_failed_read()
    {
        var game = new Offline((key, _) => key == "flash.getGameObjectS:loginInfo.strUsername"
            ? throw new InvalidOperationException("Mira refused the read.")
            : null);
        var bot = game.Bot();
        var packets = 0;
        bot.Events.ExtensionPacketReceived += _ => packets++;
        var afk = JObject.Parse("""{"params":{"type":"str","dataObj":["uotls","-1","hero","afk:true"]}}""");

        bot.EventSource.Extension(afk);
        Assert.DoesNotContain(game.Calls, call => call["args"]?[0]?.ToString() == "loginInfo.strUsername");

        bot.Events.PlayerAFK += () => { };
        bot.EventSource.Extension(afk);

        Assert.Equal(2, packets);
    }
}
