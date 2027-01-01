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
                "1":{"iQtyNow":9},"2":{"iQtyNow":"2"},"3":{},"4":{},"ignored":{}
            }}}}
            """));

        Assert.Equal([(1, 9), (2, 2), (3, 4)], received.Select(row => (row.Item.ID, row.Count)));
        Assert.Equal(7, Assert.IsType<InventoryItem>(received[0].Item).CharItemID);
        Assert.IsType<ItemBase>(received[1].Item);
        Assert.IsType<InventoryItem>(received[2].Item);
        Assert.Equal(1, invalidations);
        Assert.Equal([1, 2, 3, 4], game.Calls.Select(call => (int)call["args"]![0]!));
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
    public void Extension_packets_reach_scripts_with_or_without_a_raw_listener()
    {
        var bot = Offline.Bot();
        var received = new List<string>();
        bot.Events.ExtensionPacketReceived += _ => received.Add("event");
        var item = new JsonObject { ["event"] = "extensionResponse", ["packet"] = """{ "type": "str", "dataObj": ["chatm","hi"] }""" };

        Runner.Deliver(bot, (Flash)bot.Flash, item);
        bot.Flash.FlashCall += (function, args) => received.Add($"{function} {args[0]}");
        Runner.Deliver(bot, (Flash)bot.Flash, item);

        Assert.Equal(["event", """pext {"params":{"type":"str","dataObj":["chatm","hi"]}}""", "event"], received);
    }

    [Fact]
    public void Extension_packets_stay_separate_after_a_large_or_malformed_message()
    {
        var bot = Offline.Bot();
        var received = new List<string>();
        bot.Events.ExtensionPacketReceived += packet => received.Add((string)packet["params"]["text"]);
        void Deliver(string packet) => Runner.Deliver(bot, (Flash)bot.Flash, new JsonObject { ["event"] = "extensionResponse", ["packet"] = packet });
        var text = new string('x', 8192);
        var large = $$"""{"text":"{{text}}"}""";

        Assert.Throws<Newtonsoft.Json.JsonReaderException>(() => Deliver(large + "{}"));
        Assert.Throws<Newtonsoft.Json.JsonReaderException>(() => Deliver(large[..^1]));
        Deliver(large);
        Deliver("""{"text":"ok"}""");

        Assert.Equal([text, "ok"], received);
    }

    [Fact]
    public void Raw_packets_reach_listeners_without_the_debug_length()
    {
        var bot = Offline.Bot();
        var cells = new List<(string Cell, string Pad)>();
        var packets = new List<string>();
        bot.Events.CellChanged += (_, cell, pad) => cells.Add((cell, pad));
        void Deliver(string line) => Runner.Deliver(bot, (Flash)bot.Flash, new JsonObject { ["event"] = "smartFoxDebug", ["line"] = line });

        Deliver("[Sending - STR]: %xt%zm%moveToCell%1%Start%Left%");
        bot.Flash.FlashCall += (function, args) => packets.Add($"{function} {args[0]}");
        Deliver("[Sending - STR]: %xt%zm%moveToCell%1%Enter%Spawn%, (len: 33)");
        Deliver("[Sending - STR]: %xt%zm%moveToCell%1%Enter%, (len: 27)");
        Deliver("[ RECEIVED ]: %xt%pong%, (len: 9)");

        Assert.Equal([("Start", "Left"), ("Enter", "Spawn")], cells);
        Assert.Equal(["packet %xt%zm%moveToCell%1%Enter%Spawn%", "packet %xt%zm%moveToCell%1%Enter%", "packetFromServer %xt%pong%"], packets);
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
    public void The_quantity_after_a_shop_item_does_not_change_its_id()
    {
        var bot = Offline.Bot();
        var purchases = new List<(int Shop, int Item, int Listing)>();
        bot.Events.TryBuyItem += (shop, item, listing) => purchases.Add((shop, item, listing));

        bot.EventSource.Sent("%xt%zm%buyItem%42%12%8%37%6%");

        Assert.Equal([(8, 12, 37)], purchases);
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
