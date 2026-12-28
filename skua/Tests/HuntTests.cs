using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;
using Skua.Core.Models;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Tests;

public class HuntTests
{
    private const string Den = """
        [{"MonID":7,"MonMapID":12,"strMonName":"Bat","strFrame":"Den","intHP":8,"intState":1},
         {"MonID":7,"MonMapID":11,"strMonName":"Bat","strFrame":"Den","intHP":20,"intState":1},
         {"MonID":8,"MonMapID":15,"strMonName":"Wolf","strFrame":"Den","intHP":45,"intState":1}]
        """;

    private sealed class Room
    {
        public readonly Offline Game;
        public readonly MiraBot Bot;
        public string Map = Den;
        public string Available = Den;
        public string Cell = "Den";
        public string? Blocked;
        public readonly Dictionary<string, string> AddedItems = [];
        public JsonObject? PendingDrop;
        public bool HasItem;
        public bool HasTempItem;
        public Func<bool> Targeted = () => false;
        public Func<bool> Attack = () => true;
        public Action<string>? OnCall;
        public IEnumerable<JsonObject> Attacks => Game.Calls.Where(call => (string?)call["op"] == "attack");

        public Room()
        {
            Game = new Offline(Answer);
            Bot = Game.Bot();
            Bot.Options.ActionDelay = 0;
            Bot.Options.HuntDelay = 0;
            Bot.Wait.WAIT_SLEEP = 5;
        }

        private JsonNode? Answer(string key, JsonObject call)
        {
            if (Game.Calls.Count > 100)
                Bot.Stop();
            OnCall?.Invoke(key);
            if (key == "skua.jump")
            {
                var destination = (string)call["cell"]!;
                if (destination == Blocked)
                    return false;
                Cell = destination;
                return true;
            }
            return key switch
            {
                "skua.getMonsters:" => Map,
                "skua.availableMonsters:" => Available,
                "flash.getGameObject:world.strFrame" => $"\"{Cell}\"",
                "flash.getGameObject:world.strPad" => "\"Right\"",
                "drops.item" => PendingDrop,
                _ when AddedItems.TryGetValue(key, out var rows) => rows,
                _ when (string?)call["function"] == "skua.hasItem" => (bool)call["args"]![2]! ? HasTempItem : HasItem,
                "player.state" => "combat",
                "skua.hasTarget:" => Targeted(),
                "skua.wait" => true,
                "combat.attack" => Attack(),
                _ => null,
            };
        }

        public void Deliver(string data) => Runner.Deliver(Bot, (Flash)Bot.Flash, new JsonObject
        {
            ["event"] = "extensionResponse",
            ["packet"] = $$"""{"type":"json","dataObj":{{data}}}""",
        });

        public void AddGem()
        {
            AddedItems["skua.findAddedItem:2"] = """{"inventory":[{"ItemID":2,"sName":"Gem","iQty":4}]}""";
            Deliver("""{"cmd":"addItems","items":{"2":{"iQtyNow":4}}}""");
        }

        public void Drop() => Deliver("""
            {"cmd":"dropItem","items":{"1":{"ItemID":1,"sName":"Ore"},"2":{"ItemID":2,"sName":"Gem"}}}
            """);
    }

    [Theory]
    [InlineData(11, 11, 6)]
    [InlineData(7, 12, 5)]
    public void A_map_id_uses_native_hunt_and_a_species_id_chooses_its_weakest_spawn(int id, int spawn, int calls)
    {
        var room = new Room();
        room.Bot.Hunt.Monster(id);

        Assert.NotEmpty(room.Attacks);
        Assert.All(room.Attacks, attack => Assert.Equal(spawn, (int)attack["query"]!["monMapId"]!));
        Assert.Equal(id == 11 ? [11] : Array.Empty<int>(), room.Game.Calls
            .Where(call => (string?)call["op"] == "hunt").Select(call => (int)call["query"]!["monMapId"]!));
        Assert.Equal(calls, room.Game.Calls.Count);
    }

    private static string Overlap(int batHp = 20) => $$"""
        [{"MonID":7,"MonMapID":2,"strMonName":"Bat","strFrame":"Den","intHP":{{batHp}},"intState":1},
         {"MonID":2,"MonMapID":4,"strMonName":"Wolf","strFrame":"Den","intHP":8,"intState":1}]
        """;

    [Fact]
    public void A_script_pause_cancels_the_target_instead_of_attacking_by_name_id_or_monster()
    {
        var room = new Room();
        var combat = room.Bot.Combat;
        var bat = new Monster { ID = 7, MapID = 12 };

        combat.StopAttacking = true;
        Assert.False(combat.Attack("*"));
        Assert.False(combat.Attack(7));
        Assert.False(combat.Attack(bat));
        Assert.Equal(["cancelTarget", "cancelTarget", "cancelTarget"],
            room.Game.Calls.Select(call => (string?)call["op"]));

        combat.StopAttacking = false;
        Assert.True(combat.Attack("*"));
        Assert.True(combat.Attack(7));
        Assert.True(combat.Attack(bat));
        Assert.Equal(3, room.Attacks.Count());
    }

    [Fact]
    public void A_spawn_takes_precedence_over_a_weaker_species_with_the_same_number()
    {
        var room = new Room { Map = Overlap(), Available = Overlap() };
        var bat = new Monster { ID = 7, MapID = 2 };
        Assert.True(room.Bot.Combat.Attack(2));
        Assert.True(room.Bot.Combat.Attack(bat));
        room.Bot.Kill.Monster(2);
        room.Bot.Kill.Monster(bat, CancellationToken.None);
        room.Bot.Hunt.Monster(2);
        room.Bot.Hunt.Monster(bat);
        room.Bot.Hunt.WithPriority(bat, HuntPriorities.LowHP);

        Assert.Equal([2, 2, 2, 2, 2, 2, 2], room.Attacks.Select(a => (int)a["query"]!["monMapId"]!));
    }

    [Fact]
    public void A_missing_instance_never_falls_back_to_a_matching_species()
    {
        var room = new Room { Map = Overlap(), Available = """[{"MonID":2,"MonMapID":4,"intHP":8,"intState":1}]""" };
        room.Bot.Wait.OverrideTimeout = true;
        room.Bot.Wait.MonsterActionTimeout = 1;
        var bat = new Monster { ID = 7, MapID = 2 };

        Assert.False(room.Bot.Combat.Attack(bat));
        room.Bot.Kill.Monster(bat);
        room.Bot.Hunt.Monster(2);
        room.Bot.Hunt.Monster(bat, CancellationToken.None);
        Assert.Empty(room.Attacks);
    }

    [Fact]
    public void A_species_search_ignores_a_weaker_spawn_with_the_same_number()
    {
        var room = new Room { Map = Overlap(1), Available = Overlap(1) };
        room.Bot.Hunt.WithPriority(2, HuntPriorities.HighHP);
        room.Bot.Hunt.WithPriority(2, HuntPriorities.None);
        Assert.Equal([4, 4], room.Attacks.Select(a => (int)a["query"]!["monMapId"]!));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void An_ordinary_hunt_attacks_the_living_local_spawn_in_one_scan(bool bySpecies)
    {
        var room = new Room
        {
            Available = """
                [{"MonID":7,"MonMapID":12,"strMonName":"Bat","intHP":1,"intState":0},
                 {"MonID":7,"MonMapID":13,"strMonName":"Bat","intHP":0,"intState":1},
                 {"MonID":7,"MonMapID":11,"strMonName":"Bat","intHP":20,"intState":1}]
                """,
        };

        if (bySpecies)
            room.Bot.Hunt.Monster(7);
        else
            room.Bot.Hunt.Monster("Bat");

        Assert.Equal(11, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Single(room.Game.Calls, c => (string?)c["function"] == "skua.availableMonsters");
        Assert.Equal(5, room.Game.Calls.Count);
    }

    [Fact]
    public void A_defeated_spawn_does_not_redirect_an_attack_to_a_species_with_the_same_id()
    {
        var room = new Room { Available = Overlap(0) };

        Assert.False(room.Bot.Combat.Attack(2));
        Assert.Single(room.Game.Calls);
        Assert.Empty(room.Attacks);
    }

    [Fact]
    public void Hunting_an_instance_does_not_switch_to_a_weaker_member_of_its_species()
    {
        var room = new Room();
        var bat = new Monster { ID = 7, MapID = 11 };
        room.Bot.Hunt.Monster(bat);
        room.Bot.Hunt.WithPriority(bat, HuntPriorities.LowHP, CancellationToken.None);
        Assert.Equal([11, 11], room.Attacks.Select(a => (int)a["query"]!["monMapId"]!));
    }

    [Fact]
    public void A_hunt_tries_names_in_order_and_moves_to_a_living_spawn()
    {
        var room = new Room { Cell = "Entry" };
        room.Bot.Hunt.Monster("Ghost|wolf|Bat");

        Assert.Equal("Den", room.Cell);
        Assert.Equal(15, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Equal(6, room.Game.Calls.Count);
    }

    [Theory]
    [InlineData(HuntPriorities.None)]
    [InlineData(HuntPriorities.HighHP)]
    public void A_refused_jump_skips_the_blocked_cell_and_tries_the_next_spawn_in_one_scan(HuntPriorities priority)
    {
        var room = new Room
        {
            Cell = "Entry",
            Blocked = "Locked",
            Map = """
                [{"MonID":7,"MonMapID":14,"strMonName":"Bat","strFrame":"Locked","intHP":70,"intState":1},
                 {"MonID":7,"MonMapID":13,"strMonName":"Bat","strFrame":"Locked","intHP":40,"intState":1},
                 {"MonID":7,"MonMapID":12,"strMonName":"Bat","strFrame":"Den","intHP":8,"intState":1}]
                """,
        };
        var scans = 0;
        room.OnCall = key =>
        {
            if (key == "skua.getMonsters:" && ++scans > 1)
                room.Bot.Stop();
        };

        room.Bot.Hunt.WithPriority("Bat", priority);

        Assert.Equal(["Locked", "Den"], room.Game.Calls.Where(call => (string?)call["op"] == "jump")
            .Select(call => (string?)call["cell"]));
        Assert.Equal(12, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Equal(7, room.Game.Calls.Count);
    }

    [Theory]
    [InlineData(HuntPriorities.HighHP, 15)]
    [InlineData(HuntPriorities.LowHP, 12)]
    [InlineData(HuntPriorities.LowHP | HuntPriorities.HighHP, 15)]
    public void Priority_selects_a_living_species_before_attacking(HuntPriorities priority, int expected)
    {
        var room = new Room();
        room.Bot.Hunt.WithPriority(" Bat |wolf", priority);
        Assert.Equal(expected, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
    }

    [Fact]
    public void A_rejected_priority_attack_tries_the_next_living_target_in_the_same_scan()
    {
        var attempts = 0;
        var room = new Room { Attack = () => ++attempts == 2 };

        room.Bot.Hunt.WithPriority("*", HuntPriorities.HighHP);

        Assert.Equal([15, 11], room.Attacks.Select(a => (int)a["query"]!["monMapId"]!));
        Assert.Equal(6, room.Game.Calls.Count);
    }

    [Fact]
    public void A_name_farm_finds_a_living_match_of_another_species()
    {
        var room = new Room
        {
            Map = """
                [{"MonID":9,"MonMapID":16,"strMonName":"Bat","strFrame":"Entry","intHP":0,"intState":0},
                 {"MonID":7,"MonMapID":12,"strMonName":"Bat","strFrame":"Den","intHP":8,"intState":1}]
                """,
        };
        var scans = 0;
        room.OnCall = key =>
        {
            if (key == "skua.getMonsters:" && ++scans > 1)
                room.Bot.Stop();
        };
        room.Attack = () =>
        {
            room.AddGem();
            return true;
        };

        room.Bot.Hunt.ForItem("Bat", "Gem", 4);

        Assert.Equal(12, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Equal(8, room.Game.Calls.Count);
    }

    [Fact]
    public void Spawn_timeout_leaves_one_attack_attempt_and_rejection_skips_the_death_wait()
    {
        var room = new Room
        {
            Available = """[{"MonID":8,"MonMapID":15,"strMonName":"Wolf","strFrame":"Den","intHP":0,"intState":1}]""",
            Attack = () => false
        };
        room.Bot.Wait.OverrideTimeout = true;
        room.Bot.Wait.MonsterActionTimeout = 2;
        room.Bot.Kill.Monster("Wolf", CancellationToken.None);

        Assert.Equal("Wolf", (string?)Assert.Single(room.Attacks)["query"]);
        Assert.Equal(3, room.Game.Calls.Count(call => (string?)call["function"] == "skua.availableMonsters"));
        Assert.Equal(7, room.Game.Calls.Count);
    }

    [Theory]
    [InlineData("skua.getMonsters:", false)]
    [InlineData("flash.getGameObject:world.strFrame", false)]
    [InlineData("player.state", true)]
    [InlineData("skua.availableMonsters:", false)]
    [InlineData("combat.attack", true)]
    [InlineData("skua.hasTarget:", true)]
    public async Task Cancellation_interrupts_pending_replies_and_releases_only_an_attempted_attack(string step, bool attacked)
    {
        using var cancel = new CancellationTokenSource();
        var pending = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var room = new Room { Targeted = () => true };
        room.Game.BeforeReply = (key, token) =>
        {
            if (key == "flash.getGameObject:world.strPad")
            {
                cancel.Cancel();
                token.ThrowIfCancellationRequested();
            }
            if (key != step)
                return;
            pending.SetResult();
            token.WaitHandle.WaitOne();
            token.ThrowIfCancellationRequested();
        };

        var test = TestContext.Current.CancellationToken;
        var hunt = Task.Run(() =>
        {
            room.Bot.Hunt.Monster("Bat", cancel.Token);
            return room.Bot.Player.Pad;
        }, test);
        try
        {
            await pending.Task.WaitAsync(TimeSpan.FromSeconds(2), test);
            Assert.Equal("Right", room.Bot.Player.Pad);
            Assert.Equal("Right", await hunt.WaitAsync(TimeSpan.FromSeconds(2), test));
            Assert.Equal(attacked ? ["attack", "cancelAutoAttack", "cancelTarget"] : Array.Empty<string>(),
                room.Game.Calls.Where(call => (string?)call["domain"] == "combat").Select(call => (string?)call["op"]));
        }
        finally
        {
            room.Bot.Stop();
        }
    }

    [Fact]
    public void Cancelling_a_nested_hunt_preserves_the_enclosing_wait_and_skill_controls()
    {
        using var outer = new CancellationTokenSource();
        using var inner = new CancellationTokenSource();
        var room = new Room();
        room.OnCall = key =>
        {
            if (key != "combat.attack")
                return;
            inner.Cancel();
            room.Bot.Skills.SkillInterval = 42;
        };

        room.Bot.Wait.ForTrue(() =>
        {
            room.Bot.Hunt.Monster("Bat", inner.Token);
            outer.Cancel();
            _ = room.Bot.Player.Pad;
            return true;
        }, null, 0, outer.Token);

        Assert.Equal("Right", room.Bot.Player.Pad);
        Assert.Single(room.Game.Calls, c => (string?)c["args"]?.AsArray().FirstOrDefault() == "world.strPad");
        Assert.Equal(42, room.Bot.Skills.SkillInterval);
        Assert.Equal(["attack", "cancelAutoAttack", "cancelTarget"],
            room.Game.Calls.Where(c => (string?)c["domain"] == "combat").Select(c => (string?)c["op"]));
    }

    [Theory]
    [InlineData(false, "combat.attack")]
    [InlineData(true, "combat.attack")]
    [InlineData(true, "skua.jump")]
    public async Task Cancelling_an_enclosing_wait_interrupts_the_action_delay(bool farm, string step)
    {
        using var cancel = new CancellationTokenSource();
        var room = new Room();
        room.Bot.Options.ActionDelay = 30000;
        room.OnCall = key =>
        {
            if (key == step)
                cancel.CancelAfter(50);
            else if (key == "combat.attack")
                room.Bot.EventSource.Sent("%xt%zm%moveToCell%1%Entry%Left%");
        };
        var test = TestContext.Current.CancellationToken;
        var wait = Task.Run(() =>
        {
            Assert.True(room.Bot.Wait.ForTrue(() =>
            {
                if (farm)
                    room.Bot.Kill.ForItem("Bat", "Gem", 4);
                else
                    room.Bot.Kill.Monster("Bat");
                return true;
            }, null, 0, cancel.Token));
            return room.Bot.Player.Pad;
        }, test);

        try
        {
            Assert.Equal("Right", await wait.WaitAsync(TimeSpan.FromSeconds(2), test));
            Assert.True(cancel.IsCancellationRequested);
            Assert.Equal(farm ? ["attack", "cancelAutoAttack", "cancelTarget"] : new[] { "attack" },
                room.Game.Calls.Where(c => (string?)c["domain"] == "combat").Select(c => (string?)c["op"]));
        }
        finally
        {
            room.Bot.Stop();
        }
    }

    [Fact]
    public async Task Stopping_the_script_interrupts_pending_cleanup_after_the_enclosing_wait_returns()
    {
        using var wait = new CancellationTokenSource();
        using var pending = new ManualResetEventSlim();
        var room = new Room();
        var limit = TimeSpan.FromSeconds(3);
        room.Game.BeforeReply = (key, token) =>
        {
            if (key != "combat.cancelTarget")
                return;
            pending.Set();
            token.WaitHandle.WaitOne(limit);
            token.ThrowIfCancellationRequested();
        };
        var bot = room.Bot;
        Task? child = null;
        Assert.True(bot.Wait.ForTrue(() =>
        {
            child = Task.Run(() => bot.Kill.Monster("Bat", CancellationToken.None), TestContext.Current.CancellationToken);
            Assert.True(pending.Wait(limit, TestContext.Current.CancellationToken));
            return true;
        }, null, 0, wait.Token));
        Assert.NotNull(child);
        bot.Stop();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => child.WaitAsync(TimeSpan.FromSeconds(1), TestContext.Current.CancellationToken));
    }

    [Fact]
    public void Stopping_the_script_interrupts_an_attack_without_sending_cleanup()
    {
        using var cancel = new CancellationTokenSource();
        var room = new Room();
        room.Game.BeforeReply = (key, token) =>
        {
            if (key == "combat.attack")
            {
                room.Bot.Stop();
                token.ThrowIfCancellationRequested();
            }
        };
        Assert.ThrowsAny<OperationCanceledException>(() => room.Bot.Kill.Monster("Bat", cancel.Token));
        Assert.Equal("attack", Assert.Single(room.Game.Calls, c => (string?)c["domain"] == "combat")["op"]!.ToString());
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Farming_picks_only_matching_drops_until_quantity_is_met(bool hunt)
    {
        var room = new Room();
        var kills = 0;
        room.Targeted = () =>
        {
            room.HasItem = ++kills == 2;
            room.Drop();
            return false;
        };
        if (hunt)
            room.Bot.Hunt.ForItem(["Bat"], "gem", 2);
        else
            room.Bot.Kill.ForItem("*", "gem", 2);

        Assert.Equal(2, kills);
        Assert.Equal(hunt ? 21 : 18, room.Game.Calls.Count);
        Assert.Equal([2, 2], room.Game.Calls.Where(call => (string?)call["op"] == "accept")
            .Select(call => (int)call["query"]!["itemId"]!));
    }

    [Fact]
    public void Multi_item_goals_use_the_requested_bags_and_report_mismatched_counts()
    {
        var room = new Room
        {
            HasItem = true,
            HasTempItem = true,
        };
        room.Bot.Hunt.ForItems(["Bat", "Wolf"], ["Gem", "Ore"], [2, 3], [false, true]);
        room.Bot.Kill.ForItems("Wolf", ["Gem"], [2, 3]);

        Assert.Equal(2, room.Game.Calls.Count);
        Assert.Equal("""["Gem",2,false]""", room.Game.Calls.First()["args"]!.ToJsonString());
        Assert.Equal("""["Ore",3,true]""", room.Game.Calls.Last()["args"]!.ToJsonString());
        Assert.Contains("count", Assert.Single(room.Game.Logs).Text);
    }

    [Fact]
    public void An_attack_error_escapes_and_releases_the_drop_and_cell_handlers()
    {
        var room = new Room { Attack = () => throw new MiraException("Offline") };
        Assert.Throws<MiraException>(() => room.Bot.Kill.ForItem("Wolf", "Gem", 1));
        room.Game.Calls.Clear();
        room.Drop();
        room.Bot.EventSource.Sent("%xt%zm%moveToCell%1%Entry%Left%");

        Assert.DoesNotContain(room.Game.Calls, call => (string?)call["op"] == "accept" || (string?)call["op"] == "jump");
    }

    [Fact]
    public void The_player_attack_waits_for_target_loss_in_one_call()
    {
        var room = new Room();
        room.Bot.Kill.Player("Hero");

        Assert.Collection(room.Game.Calls,
            attack => Assert.Equal("Hero", (string?)attack["args"]![0]),
            wait => Assert.Equal("monsterDeath", (string?)wait["condition"]!["kind"]));
    }

    [Fact]
    public void Spawn_cancellation_never_starts_an_attack()
    {
        using var cancel = new CancellationTokenSource();
        var room = new Room { Available = "[]" };
        room.OnCall = key =>
        {
            if (key == "skua.availableMonsters:")
                cancel.Cancel();
        };
        room.Bot.Kill.Monster("Wolf", cancel.Token);
        room.Bot.Kill.Monster(7, cancel.Token);

        Assert.Empty(room.Attacks);
        Assert.Equal(2, room.Game.Calls.Count);
    }

    [Fact]
    public void A_failed_map_hunt_does_not_fall_through_to_an_attack()
    {
        var room = new Room();
        room.OnCall = key =>
        {
            if (key == "combat.hunt")
                throw new MiraException("Offline");
        };
        Assert.Throws<MiraException>(() => room.Bot.Hunt.Monster(11));
        Assert.Empty(room.Attacks);
    }

    [Theory]
    [InlineData(false, null)]
    [InlineData(true, null)]
    [InlineData(false, 0)]
    [InlineData(true, 20)]
    public void High_hp_moves_once_to_the_selected_spawn(bool bySpecies, int? localHp)
    {
        const string remote = """{"MonID":7,"MonMapID":14,"strMonName":"Bat","strFrame":"Entry","intHP":70,"intState":1}""";
        var local = $$"""{"MonID":7,"MonMapID":11,"strMonName":"Bat","strFrame":"Den","intHP":{{localHp}},"intState":1}""";
        var room = new Room
        {
            Map = localHp is null ? $"[{remote}]" : $"[{local},{remote}]",
            Available = localHp is null ? "[]" : $"[{local}]",
        };
        room.OnCall = key =>
        {
            if (key == "skua.jump")
                room.Available = $"[{remote}]";
        };

        if (bySpecies)
            room.Bot.Hunt.WithPriority(7, HuntPriorities.HighHP);
        else
            room.Bot.Hunt.WithPriority("Bat", HuntPriorities.HighHP);

        Assert.Equal(6, room.Game.Calls.Count);
        Assert.Single(room.Game.Calls, call => (string?)call["function"] == "skua.getMonsters");
        Assert.Single(room.Game.Calls, call => (string?)call["op"] == "jump");
        Assert.Equal(14, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
    }

    [Fact]
    public void A_named_hunt_starts_in_the_current_cell_even_when_another_cell_is_listed_first()
    {
        var room = new Room
        {
            Map = """
                [{"MonID":7,"MonMapID":14,"strMonName":"Bat","strFrame":"Entry","intHP":70,"intState":1},
                 {"MonID":7,"MonMapID":11,"strMonName":"Bat","strFrame":"Den","intHP":20,"intState":1}]
                """,
        };
        room.Bot.Hunt.Monster("Bat");

        Assert.Single(room.Attacks);
        Assert.Equal("Den", room.Cell);
        Assert.Equal(5, room.Game.Calls.Count);
    }

    [Fact]
    public void The_first_priority_jump_does_not_wait_for_the_hunt_delay()
    {
        var room = new Room { Cell = "Entry" };
        room.Bot.Options.HuntDelay = 30000;
        using var cancel = new CancellationTokenSource(TimeSpan.FromSeconds(2));
        room.Bot.Hunt.WithPriority("Bat", HuntPriorities.HighHP, cancel.Token);
        Assert.Single(room.Attacks);
    }

    [Theory]
    [InlineData(1, 1, 11)]
    [InlineData(0, 1, 12)]
    [InlineData(1, 0, 12)]
    public void High_hp_requires_a_living_spawn_on_the_map_and_in_the_cell(int mapState, int cellState, int expected)
    {
        static string Bats(int state) => $$"""
            [{"MonID":7,"MonMapID":12,"strMonName":"Bat","strFrame":"Den","intHP":8,"intState":1},
             {"MonID":7,"MonMapID":11,"strMonName":"Bat","strFrame":"Den","intHP":20,"intState":{{state}}}]
            """;
        var room = new Room { Map = Bats(mapState), Available = Bats(cellState) };
        room.Bot.Hunt.WithPriority(7, HuntPriorities.HighHP);

        Assert.Equal(expected, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Equal(5, room.Game.Calls.Count);
    }

    [Fact]
    public void Close_takes_precedence_over_health_and_ignores_defeated_monsters()
    {
        var room = new Room
        {
            Map = """
                [{"MonID":8,"MonMapID":15,"strMonName":"Wolf","strFrame":"Entry","intHP":45,"intState":1},
                 {"MonID":9,"MonMapID":16,"strMonName":"Fox","strFrame":"Den","intHP":60,"intState":0},
                 {"MonID":7,"MonMapID":12,"strMonName":"Bat","strFrame":"Den","intHP":8,"intState":1}]
                """,
        };

        room.Bot.Hunt.WithPriority("*", HuntPriorities.Close | HuntPriorities.HighHP);

        Assert.Equal(12, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Equal(5, room.Game.Calls.Count);
    }

    [Fact]
    public void An_unavailable_priority_target_does_not_hide_another_in_the_same_cell()
    {
        var room = new Room
        {
            Available = """[{"MonID":7,"MonMapID":11,"strMonName":"Bat","strFrame":"Den","intHP":20,"intState":1}]""",
        };
        using var cancel = new CancellationTokenSource();
        var scans = 0;
        room.OnCall = key =>
        {
            if (key == "skua.getMonsters:" && ++scans > 1)
                cancel.Cancel();
        };
        room.Bot.Hunt.WithPriority("*", HuntPriorities.HighHP, cancel.Token);

        Assert.Equal(11, (int)Assert.Single(room.Attacks)["query"]!["monMapId"]!);
        Assert.Equal(1, scans);
    }

    [Theory]
    [InlineData("skua.availableMonsters:")]
    [InlineData("combat.attack")]
    [InlineData("skua.hasTarget:")]
    public async Task Cancellation_interrupts_long_waits(string step)
    {
        using var cancel = new CancellationTokenSource();
        var waiting = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var room = new Room { Targeted = () => true };
        if (step == "skua.availableMonsters:")
            room.Available = "[]";
        if (step == "combat.attack")
            room.Bot.Options.ActionDelay = 30000;
        room.Bot.Wait.WAIT_SLEEP = 30000;
        room.OnCall = key =>
        {
            if (key == step)
                waiting.TrySetResult();
        };
        var test = TestContext.Current.CancellationToken;
        var kill = Task.Run(() => room.Bot.Kill.Monster("Bat", cancel.Token), test);
        try
        {
            await waiting.Task.WaitAsync(TimeSpan.FromSeconds(2), test);
            cancel.Cancel();
            await kill.WaitAsync(TimeSpan.FromSeconds(2), test);
            Assert.Equal(step == "skua.availableMonsters:" ? Array.Empty<string>() : ["attack", "cancelAutoAttack", "cancelTarget"],
                room.Game.Calls.Where(call => (string?)call["domain"] == "combat").Select(call => (string?)call["op"]));
        }
        finally
        {
            room.Bot.Stop();
        }
    }

    [Theory]
    [InlineData("flash.getGameObject:world.strFrame")]
    [InlineData("skua.jump")]
    public void A_cancelled_move_stops_before_the_next_game_call(string step)
    {
        using var cancel = new CancellationTokenSource();
        var room = new Room { Cell = "Entry" };
        room.OnCall = key =>
        {
            if (key == step)
                cancel.Cancel();
        };
        room.Bot.Hunt.Monster("Bat", cancel.Token);

        Assert.True(cancel.IsCancellationRequested);
        Assert.Equal(step.StartsWith("flash.") ? 2 : 3, room.Game.Calls.Count);
    }

    [Theory]
    [InlineData("getDrop", 2)]
    [InlineData("getDrop", 3)]
    [InlineData("addItems", 2)]
    public void Loot_during_the_initial_inventory_read_finishes_before_combat(string command, int itemId)
    {
        var room = new Room { Attack = () => throw new InvalidOperationException() };
        room.Game.BeforeReply = (key, _) =>
        {
            if (key != "skua.hasItem:Gem")
                return;
            room.Game.BeforeReply = null;
            if (command == "addItems")
                room.AddGem();
            else
            {
                room.HasItem = true;
                room.Deliver($$"""{"cmd":"getDrop","ItemID":{{itemId}},"bSuccess":1,"bBank":false,"iQtyNow":4}""");
            }
        };

        room.Bot.Kill.ForItem("Bat", "Gem", 4);

        Assert.Empty(room.Attacks);
        Assert.Equal(2, room.Game.Calls.Count);
        Assert.Equal(command == "addItems" ? 1 : 2, room.Game.Calls.Count(call => (string?)call["function"] == "skua.hasItem"));
        Assert.DoesNotContain(room.Game.Calls, call => (string?)call["op"] == "accept");
    }

    [Theory]
    [InlineData(false, 0)]
    [InlineData(false, 3)]
    [InlineData(true, 0)]
    [InlineData(true, 3)]
    public void Goals_read_one_flag_initially_and_per_pickup(bool temporary, int pickups)
    {
        var room = new Room
        {
            HasItem = pickups == 0,
            HasTempItem = pickups == 0,
            Attack = () => throw new InvalidOperationException(),
        };
        var received = 0;
        room.Game.BeforeReply = (_, _) =>
        {
            if (received == pickups)
                return;
            room.HasItem = room.HasTempItem = ++received == pickups;
            room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":1,"bBank":0,"iQtyNow":4}""");
        };

        room.Bot.Kill.ForItem("Bat", "gem", 4, temporary);

        Assert.Equal(pickups + 1, room.Game.Calls.Count);
        Assert.All(room.Game.Calls, call =>
        {
            Assert.Equal("skua.hasItem", (string?)call["function"]);
            Assert.Equal(new JsonArray("gem", 4, temporary).ToJsonString(), call["args"]!.ToJsonString());
        });
    }

    [Fact]
    public void Zero_quantity_needs_no_bag_read()
    {
        var room = new Room();
        room.Bot.Kill.ForItem("Bat", "Gem", 0);
        Assert.Empty(room.Game.Calls);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Stopping_during_a_temporary_read_cancels_the_hunt_before_combat(bool replyArrives)
    {
        var room = new Room { HasTempItem = true };
        room.Game.BeforeReply = (_, token) =>
        {
            room.Bot.Stop();
            if (!replyArrives)
                token.ThrowIfCancellationRequested();
        };

        Assert.ThrowsAny<OperationCanceledException>(() => room.Bot.Hunt.ForItem("Bat", "gem", 4, true));
        Assert.Single(room.Game.Calls);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Pickups_recheck_only_the_requested_bag_even_without_an_initial_item_id(bool temporary)
    {
        var room = new Room();
        room.Attack = () =>
        {
            room.HasItem = temporary;
            room.HasTempItem = !temporary;
            room.Deliver("""{"cmd":"getDrop","ItemID":"2","bSuccess":"1","bBank":"0","iQtyNow":4}""");
            return true;
        };
        room.Targeted = () =>
        {
            room.HasItem = true;
            room.HasTempItem = true;
            room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":true}""");
            return true;
        };

        room.Bot.Kill.ForItems(["Bat"], ["Gem"], [4], [temporary]);

        Assert.Single(room.Attacks);
        Assert.Single(room.Game.Calls, c => (string?)c["function"] == "skua.hasTarget");
        Assert.Equal(["attack", "cancelAutoAttack", "cancelTarget"],
            room.Game.Calls.Where(c => (string?)c["domain"] == "combat").Select(c => (string?)c["op"]));
        Assert.Equal(3, room.Game.Calls.Count(c => (string?)c["function"] == "skua.hasItem"));
        Assert.DoesNotContain(room.Game.Calls, c => (string?)c["op"] == "accept");
    }

    [Fact]
    public void Failed_banked_and_other_bot_pickups_do_not_recheck_the_goal()
    {
        var room = new Room();
        var other = new Room();
        room.Game.BeforeReply = (key, _) =>
        {
            if (key != "skua.hasItem:Gem")
                return;
            room.Game.BeforeReply = null;
            room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":0}""");
            room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":1,"bBank":1}""");
            other.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":1}""");
        };
        room.Attack = () =>
        {
            room.HasItem = true;
            room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":1}""");
            return true;
        };

        room.Bot.Hunt.ForItems("Bat", ["Gem"], [4]);

        Assert.Empty(other.Game.Calls);
        Assert.Single(room.Attacks);
        Assert.Equal(2, room.Game.Calls.Count(c => (string?)c["function"] == "skua.hasItem"));
        Assert.DoesNotContain(room.Game.Calls, c => (string?)c["args"]?.AsArray().FirstOrDefault() == "world.bankinfo.items");
        Assert.DoesNotContain(room.Game.Calls, c => (string?)c["op"] == "accept");
    }

    [Fact]
    public void A_pickup_batch_with_an_unrelated_item_rechecks_once()
    {
        var room = new Room();
        room.Game.BeforeReply = (_, _) =>
        {
            room.Game.BeforeReply = null;
            room.AddedItems["skua.findAddedItem:4"] = """{"inventory":[{"ItemID":4,"sName":"Gemstone","iQty":4}]}""";
            room.Deliver("""{"cmd":"getDrop","ItemID":3,"bSuccess":1}""");
            room.Deliver("""{"cmd":"addItems","items":{"4":{"iQtyNow":4}}}""");
            room.Deliver("""{"cmd":"getDrop","ItemID":9,"bSuccess":1}""");
        };
        room.Attack = () =>
        {
            room.AddGem();
            return true;
        };

        room.Bot.Hunt.ForItem("Bat", "Gem", 4);

        Assert.Single(room.Attacks);
        Assert.Equal(2, room.Game.Calls.Count(c => (string?)c["function"] == "skua.hasItem"));
        Assert.DoesNotContain(room.Game.Calls, c => (string?)c["op"] == "accept");
    }

    [Fact]
    public void A_malformed_drop_does_not_hide_a_later_pickup()
    {
        const string drops = """
            {"cmd":"dropItem","items":{"1":{"ItemID":1,"sName":"Ore","EnhPatternID":null},"2":{"ItemID":2,"sName":"Gem"}}}
            """;
        var room = new Room { Attack = () => throw new InvalidOperationException() };
        room.Game.BeforeReply = (_, _) =>
        {
            room.Game.BeforeReply = null;
            room.Deliver(drops);
        };
        room.OnCall = key => room.HasItem |= key == "drops.accept";

        room.Bot.Hunt.ForItem("Bat", "Gem", 1);

        Assert.Equal(2, (int)Assert.Single(room.Game.Calls, c => (string?)c["op"] == "accept")["query"]!["itemId"]!);
        Assert.Equal(3, room.Game.Calls.Count);
    }

    [Theory]
    [InlineData("""{"14":{"iQty":3}}""", true)]
    [InlineData("""{"14":{"ItemID":null,"iQty":3}}""", true)]
    [InlineData("""[{"ItemID":"14","iQty":3}]""", true)]
    [InlineData("""{"14":{"sName":"Hide","iQty":3}}""", false)]
    [InlineData("""[{"ItemID":14,"sName":"Hide","iQty":3}]""", false)]
    public void Farming_by_name_picks_up_the_offered_id_once(string items, bool needsName)
    {
        var room = new Room
        {
            Attack = () => throw new InvalidOperationException(),
            PendingDrop = new JsonObject { ["itemId"] = 14, ["name"] = " Hide ", ["quantity"] = 8 },
        };
        var drops = new List<(int Id, string Name, int Quantity)>();
        room.Bot.Events.ItemDropped += (item, _, _) => drops.Add((item.ID, item.Name, item.Quantity));
        room.Game.BeforeReply = (_, _) =>
        {
            room.Game.BeforeReply = null;
            room.Deliver("""{"cmd":"monsterDrops","items":{"14":{"sName":"Hide","sType":"Resource"}}}""");
            room.Deliver($$"""{"cmd":"dropItem","items":{{items}}}""");
        };
        room.OnCall = key =>
        {
            if (key != "drops.accept")
                return;
            room.HasItem = true;
            room.Deliver("""{"cmd":"getDrop","ItemID":14,"bSuccess":1}""");
        };

        room.Bot.Hunt.ForItem("Bat", "hide", 3);

        Assert.Equal([(14, "Hide", 3)], drops);
        var calls = room.Game.Calls.Select(call => (string?)(call["function"] ?? call["op"]));
        Assert.Equal(needsName ? ["skua.hasItem", "item", "accept", "skua.hasItem"] : ["skua.hasItem", "accept", "skua.hasItem"], calls);
        Assert.All(room.Game.Calls.Where(call => (string?)call["domain"] == "drops"),
            call => Assert.Equal(14, (int)call["query"]!["itemId"]!));
    }

    [Theory]
    [InlineData("""{"14":{"iQtyNow":3}}""", false)]
    [InlineData("""{"88":{"ItemID":"14","iQtyNow":3}}""", false)]
    [InlineData("""[{"ItemID":14,"iQtyNow":"3"}]""", false)]
    [InlineData("""[null,{"sName":"Missing ID"},{"ItemID":"14","iQty":1}]""", true)]
    public void Awards_finish_the_goal_without_requesting_a_pickup(string items, bool recount)
    {
        var room = new Room
        {
            Attack = () => throw new InvalidOperationException(),
            AddedItems = { ["skua.findAddedItem:14"] = """{"inventory":[{"ItemID":14,"sName":"Hide","iQty":3}]}""" },
        };
        room.Game.BeforeReply = (_, _) =>
        {
            room.Game.BeforeReply = null;
            room.HasItem = true;
            room.Deliver($$"""{"cmd":"addItems","items":{{items}}}""");
        };

        room.Bot.Kill.ForItem("Bat", "Hide", 3);

        var calls = room.Game.Calls.Select(call => (string?)call["function"]);
        Assert.Equal(recount ? ["skua.hasItem", "skua.findAddedItem", "skua.hasItem"] : ["skua.hasItem", "skua.findAddedItem"], calls);
        Assert.Equal(14, (int)room.Game.Calls.ElementAt(1)["args"]![0]!);
    }

    [Fact]
    public void A_bad_quantity_does_not_hide_a_later_added_stack()
    {
        var room = new Room
        {
            Attack = () => throw new InvalidOperationException(),
            AddedItems =
            {
                ["skua.findAddedItem:1"] = """{"inventory":[{"ItemID":1,"sName":"Ore"}]}""",
                ["skua.findAddedItem:2"] = """{"inventory":[{"ItemID":2,"sName":"Gem","iQty":4}]}""",
            },
        };
        room.Game.BeforeReply = (_, _) =>
        {
            room.Game.BeforeReply = null;
            room.Deliver("""{"cmd":"addItems","items":{"1":{"iQtyNow":null},"2":{"iQtyNow":"4"}}}""");
        };

        room.Bot.Hunt.ForItem("Bat", "Gem", 4);

        Assert.Equal(["skua.hasItem", "skua.findAddedItem", "skua.findAddedItem"],
            room.Game.Calls.Select(c => (string?)c["function"]));
    }

    [Theory]
    [InlineData(3)]
    [InlineData(2)]
    [InlineData(0)]
    public void Same_name_drops_only_pick_up_outstanding_ids(int confirmed)
    {
        var room = new Room { Attack = () => throw new InvalidOperationException() };
        room.Game.BeforeReply = (_, _) =>
        {
            room.Game.BeforeReply = null;
            room.Drop();
            room.Deliver("""
                {"cmd":"dropItem","items":{"2":{"ItemID":2,"sName":"Gem"},"3":{"ItemID":3,"sName":"Gem"}}}
                """);
            if (confirmed != 0)
                room.Deliver($$"""{"cmd":"getDrop","ItemID":{{confirmed}},"bSuccess":1}""");
        };
        room.OnCall = key =>
        {
            if (key != "drops.accept")
                return;
            var id = (int)room.Game.Calls.Last()["query"]!["itemId"]!;
            room.HasItem = true;
            room.Deliver($$"""{"cmd":"getDrop","ItemID":{{id}},"bSuccess":1}""");
        };

        room.Bot.Kill.ForItem("Bat", "Gem", 4);

        var expected = new[] { 2, 3 }.Where(id => id != confirmed);
        Assert.Equal(expected, room.Game.Calls.Where(call => (string?)call["op"] == "accept")
            .Select(call => (int)call["query"]!["itemId"]!).Order());
        Assert.Equal(2, room.Game.Calls.Count(c => (string?)c["function"] == "skua.hasItem"));
        Assert.Empty(room.Attacks);
    }

    [Theory]
    [InlineData(true, 0)]
    [InlineData(false, 1)]
    public void A_confirmed_drop_needs_no_second_pickup_or_recount(bool alreadyPickedUp, int accepts)
    {
        var room = new Room();
        void Confirm() => room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":1}""");
        room.Attack = () =>
        {
            room.Drop();
            if (alreadyPickedUp)
                Confirm();
            return true;
        };
        room.OnCall = key =>
        {
            if (key == "drops.accept")
                Confirm();
        };
        room.Targeted = () =>
        {
            room.AddGem();
            return true;
        };

        room.Bot.Hunt.ForItem("Bat", "Gem", 4);

        Assert.Single(room.Attacks);
        Assert.Equal(accepts, room.Game.Calls.Count(c => (string?)c["op"] == "accept"));
        Assert.Equal(2, room.Game.Calls.Count(c => (string?)c["function"] == "skua.hasItem"));
    }

    [Theory]
    [InlineData("held")]
    [InlineData("complete")]
    [InlineData("stop")]
    [InlineData("error")]
    [InlineData("inventory error")]
    [InlineData("stop during recount")]
    public void A_finished_farm_does_not_retain_its_goal(string outcome)
    {
        var room = new Room();
        if (outcome == "inventory error")
            room.Game.BeforeReply = (_, _) => throw new InvalidOperationException();
        if (outcome == "held")
            room.HasItem = true;
        room.Attack = () =>
        {
            if (outcome == "stop during recount")
            {
                room.Deliver("""{"cmd":"getDrop","ItemID":2,"bSuccess":1}""");
                room.Game.BeforeReply = (key, token) =>
                {
                    if (key == "skua.hasItem:Gem")
                    {
                        room.Bot.Stop();
                        token.ThrowIfCancellationRequested();
                    }
                };
            }
            else if (outcome == "stop")
                room.Bot.Stop();
            else if (outcome == "error")
                throw new MiraException("Offline");
            else
                room.AddGem();
            return true;
        };

        var goal = FarmOnce(room, outcome);
        GC.Collect();
        Assert.False(goal.IsAlive);
        GC.KeepAlive(room.Bot);
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference FarmOnce(Room room, string outcome)
    {
        var item = new string("Gem".AsSpan());
        if (outcome == "inventory error")
            Assert.Throws<InvalidOperationException>(() => room.Bot.Kill.ForItem("Bat", item, 4));
        else if (outcome == "stop during recount")
            Assert.ThrowsAny<OperationCanceledException>(() => room.Bot.Kill.ForItem("Bat", item, 4));
        else if (outcome == "error")
            Assert.Throws<MiraException>(() => room.Bot.Kill.ForItem("Bat", item, 4));
        else
            room.Bot.Kill.ForItem("Bat", item, 4);
        return new WeakReference(item);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Unresolved_additions_recount_the_temporary_goal_once_per_batch_only_while_farming(bool hunt)
    {
        const string additions = """
            {"cmd":"addItems","items":{"2":{"iQtyNow":4},"3":{"iQtyNow":1},"4":{"iQtyNow":"bad"}}}
            """;
        const string malformed = """[{"ItemID":2,"sName":"Gem","iQty":4,"bTemp":1,"EnhPatternID":null}]""";
        var room = new Room
        {
            AddedItems =
            {
                ["skua.findAddedItem:2"] = $$"""{"temporary":{{malformed}}}""",
                ["skua.findItemsById:world.myAvatar.tempitems"] = malformed,
                ["skua.findAddedItem:3"] = """{"bank":[]}""",
                ["skua.findAddedItem:4"] = """{"inventory":[{"ItemID":4,"sName":"Ore"}]}""",
            },
        };
        room.Attack = () =>
        {
            if (room.HasTempItem)
                throw new InvalidOperationException("Attacked again after receiving the reward.");
            room.HasTempItem = true;
            room.Deliver(additions);
            return true;
        };

        if (hunt)
            room.Bot.Hunt.ForItem("Bat", "Gem", 4, true);
        else
            room.Bot.Kill.ForItem("Bat", "Gem", 4, true);

        Assert.Single(room.Attacks);
        var checks = room.Game.Calls.Where(c => (string?)c["function"] == "skua.hasItem");
        Assert.Equal(2, checks.Count());
        Assert.All(checks, c => Assert.Equal("""["Gem",4,true]""", c["args"]!.ToJsonString()));
        Assert.DoesNotContain(room.Game.Calls, c => (string?)c["op"] == "accept");

        room.Game.Calls.Clear();
        room.Deliver(additions);
        Assert.Equal(["skua.findAddedItem", "skua.findItemsById", "skua.findItemsById", "skua.findAddedItem", "skua.findAddedItem"],
            room.Game.Calls.Select(c => (string?)c["function"]));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void An_added_stack_finishes_a_mixed_case_goal_without_a_pickup(bool hunt)
    {
        var room = new Room();
        room.Attack = () =>
        {
            room.AddGem();
            return true;
        };

        if (hunt)
            room.Bot.Hunt.ForItem("Bat", "gem", 4);
        else
            room.Bot.Kill.ForItem("Bat", "gem", 4);

        Assert.Single(room.Attacks);
        Assert.Equal(hunt ? 8 : 9, room.Game.Calls.Count);
        Assert.DoesNotContain(room.Game.Calls, c => (string?)c["op"] == "accept");
        Assert.Single(room.Game.Calls, c => (string?)c["function"] == "skua.hasItem");
    }

    [Fact]
    public void A_temporary_drop_during_combat_uses_the_temporary_quantity_and_restores_the_cell()
    {
        var room = new Room();
        room.Targeted = () =>
        {
            room.Cell = "Entry";
            room.Bot.EventSource.Sent("%xt%zm%moveToCell%1%Entry%Left%");
            room.HasTempItem = true;
            room.Drop();
            return true;
        };

        room.Bot.Kill.ForItems(["Wolf", "Bat"], ["Gem"], [3], true);

        Assert.Equal("Wolf", (string?)Assert.Single(room.Attacks)["query"]);
        var jump = Assert.Single(room.Game.Calls, call => (string?)call["op"] == "jump");
        Assert.Equal("Den", (string?)jump["cell"]);
        Assert.Equal("Right", (string?)jump["pad"]);
        Assert.True((bool)jump["autoCorrect"]!);
        Assert.False((bool)jump["clientOnly"]!);
        Assert.Equal(2, room.Game.Calls.Count(c => (string?)c["function"] == "skua.hasItem"));
    }

    [Theory]
    [InlineData("skua.getMonsters:")]
    [InlineData("skua.availableMonsters:")]
    [InlineData("skua.hasTarget:")]
    [InlineData("drops.accept")]
    public void A_farm_reports_bridge_errors_and_releases_an_active_target(string failed)
    {
        var room = new Room();
        room.OnCall = key =>
        {
            if (key == failed)
                throw new MiraException("Offline");
            if (key == "skua.hasTarget:")
                room.Drop();
        };
        Assert.Throws<MiraException>(() => room.Bot.Hunt.ForItem("Bat", "Gem", 1));
        if (room.Attacks.Any())
            Assert.Single(room.Game.Calls, call => (string?)call["op"] == "cancelTarget");
    }

    [Fact]
    public void An_empty_hunt_rechecks_once_per_retry_and_stops_on_script_exit()
    {
        var room = new Room { Map = "[]" };
        room.OnCall = key =>
        {
            if (key == "skua.getMonsters:" && room.Game.Calls.Count == 2)
                room.Bot.Stop();
        };

        room.Bot.Hunt.Monster("Bat|Wolf");

        Assert.True(room.Bot.ShouldExit);
        Assert.Equal(2, room.Game.Calls.Count);
    }

    [Fact]
    public void A_failed_auto_attack_cancel_still_releases_the_target()
    {
        var room = new Room();
        room.OnCall = key =>
        {
            if (key == "combat.cancelAutoAttack")
                throw new MiraException("Offline");
        };

        Assert.Throws<MiraException>(() => room.Bot.Kill.Monster(12, CancellationToken.None));
        Assert.Single(room.Game.Calls, call => (string?)call["op"] == "cancelTarget");
    }
}
