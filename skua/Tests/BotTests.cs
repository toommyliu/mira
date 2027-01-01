using System.Diagnostics;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Skua.Core.Models.Items;
using Skua.Core.Interfaces;

namespace Mira.Skua.Tests;

public class BotTests
{
    [Fact]
    public void Reading_an_option_returns_what_the_script_set_without_calling_the_game()
    {
        var game = new Offline();
        var bot = game.Bot();

        bot.Options.InfiniteRange = true;
        bot.Options.SkipCutscenes = true;
        var calls = game.Calls.Count;

        Assert.True(bot.Options.InfiniteRange);
        Assert.True(bot.Options.SkipCutscenes);
        Assert.False(bot.Options.Magnetise);
        Assert.Equal(calls, game.Calls.Count);
    }

    [Fact]
    public void Joining_a_map_takes_the_room_from_the_scripts_options_and_not_mira()
    {
        var game = new Offline();
        var bot = game.Bot();

        bot.Map.Join("yulgar");
        bot.Options.PrivateRooms = true;
        bot.Options.PrivateNumber = 4242;
        bot.Map.Join("tercessuinotlim");
        bot.Map.Join("bludrut-9999");
        bot.Options.PrivateNumber = 0;
        bot.Map.Join("battleon");

        var joins = game.Calls.Where(call => (string?)call["op"] == "joinMap").ToList();
        Assert.Equal(["yulgar", "tercessuinotlim-4242", "bludrut-9999", "battleon-100000"],
            joins.Select(call => (string?)call["map"]));
        Assert.All(joins, call => Assert.Equal("public", (string?)call["rooms"]?["kind"]));
    }

    [Fact]
    public void A_jump_keeps_its_pad_correction_and_client_only_flags()
    {
        var game = new Offline();
        var bot = game.Bot();

        bot.Map.Jump("r2", "Left");
        bot.Map.Jump("r3", "Right", autoCorrect: false, clientOnly: true);

        Assert.Equal([
            """{"domain":"skua","op":"jump","cell":"r2","pad":"Left","autoCorrect":true,"clientOnly":false}""",
            """{"domain":"skua","op":"jump","cell":"r3","pad":"Right","autoCorrect":false,"clientOnly":true}""",
        ], game.Calls.Select(call => call.ToJsonString()));
    }

    [Fact]
    public void Walking_at_the_default_speed_leaves_speed_unspecified()
    {
        var game = new Offline();
        var player = game.Bot().Player;
        player.WalkTo(1, 2);
        player.WalkTo(3, 4, 12);

        var walks = game.Calls.ToArray();
        Assert.False(walks[0].ContainsKey("speed"));
        Assert.Equal(12, (int?)walks[1]["speed"]);
    }

    [Fact]
    public void Going_to_a_player_uses_the_games_goto_without_leaving_combat()
    {
        var game = new Offline();
        var bot = game.Bot();

        bot.Player.Goto("Artix");

        Assert.Equal(["""["world.goto","Artix"]"""], game.Calls
            .Where(call => (string?)call["function"] == "flash.callGameFunction")
            .Select(call => call["args"]!.ToJsonString()));
        Assert.DoesNotContain(game.Calls, call => (string?)call["domain"] == "player" || (string?)call["domain"] == "combat");
    }

    [Fact]
    public void A_jump_waits_the_action_delay_after_it_is_sent()
    {
        var clock = new System.Diagnostics.Stopwatch();
        TimeSpan? jumped = null;
        var bot = new Offline((key, _) =>
        {
            if (key == "skua.jump")
                jumped = clock.Elapsed;
            return null;
        }).Bot();
        bot.Options.ActionDelay = 200;

        clock.Start();
        bot.Map.Jump("r2", "Left");

        Assert.True(clock.Elapsed - jumped >= TimeSpan.FromMilliseconds(200), $"returned {(clock.Elapsed - jumped)?.TotalMilliseconds} ms after the jump");
    }

    [Fact]
    public void A_map_item_waits_the_action_delay_before_it_is_sent()
    {
        var clock = new System.Diagnostics.Stopwatch();
        TimeSpan? sent = null;
        var bot = new Offline((key, _) => key == "world.mapItem" && (sent = clock.Elapsed) is { } ? true : null).Bot();
        bot.Options.ActionDelay = 200;

        clock.Start();
        bot.Map.GetMapItem(14397);

        Assert.True(sent >= TimeSpan.FromMilliseconds(200), $"sent after {sent?.TotalMilliseconds} ms");
    }

    [Fact]
    public void Complete_and_EnsureComplete_each_turn_in_once()
    {
        var game = new Offline(new Dictionary<string, JsonNode?> { ["quests.complete"] = true });
        var bot = game.Bot();

        Assert.True(bot.Quests.Complete(7));
        Assert.True(bot.Quests.EnsureComplete(8, 42));

        var requests = game.Calls.Where(call => (string?)call["op"] == "complete").ToList();
        Assert.Equal([1, 1], requests.Select(call => (int?)call["turnIns"]));
        Assert.False(requests[0].ContainsKey("rewardItemId"));
        Assert.Equal(42, (int?)requests[1]["rewardItemId"]);
    }

    [Fact]
    public void Ensuring_several_quests_waits_the_action_delay_between_them()
    {
        var clock = new System.Diagnostics.Stopwatch();
        var accepts = new List<TimeSpan>();
        var completes = new List<TimeSpan>();
        var progress = new HashSet<int>();
        JsonNode? Send(List<TimeSpan> sends, JsonObject request, bool accept)
        {
            sends.Add(clock.Elapsed);
            var id = request["questId"]!.GetValue<int>();
            if (accept)
                progress.Add(id);
            else
                progress.Remove(id);
            return true;
        }
        var bot = new Offline((key, request) => key switch
        {
            "quests.accept" => Send(accepts, request, accept: true),
            "quests.complete" => Send(completes, request, accept: false),
            "quests.inProgress" => progress.Contains(request["questId"]!.GetValue<int>()),
            _ => null,
        }).Bot();
        bot.Options.ActionDelay = 200;

        clock.Start();
        bot.Quests.EnsureAccept(new[] { 1, 2 });
        bot.Quests.EnsureComplete(new[] { 1, 2 });

        Assert.True(accepts[1] - accepts[0] >= TimeSpan.FromMilliseconds(200), $"accepted {(accepts[1] - accepts[0]).TotalMilliseconds} ms apart");
        Assert.True(completes[1] - completes[0] >= TimeSpan.FromMilliseconds(200), $"completed {(completes[1] - completes[0]).TotalMilliseconds} ms apart");
    }

    [Fact]
    public void A_loaded_quest_is_found_by_its_id()
    {
        var bot = Offline.Bot(new()
        {
            ["flash.getGameObject:world.questTree.2566"] = """{"QuestID":2566,"sName":"Elders' Blood"}""",
        });

        Assert.True(bot.Quests.TryGetQuest(2566, out var quest));
        Assert.Equal("Elders' Blood", quest?.Name);
        Assert.False(bot.Quests.TryGetQuest(2567, out _));
        Assert.Equal(2566, bot.Quests.EnsureLoad(2566)?.ID);
    }

    [Fact]
    public void Checking_a_daily_loads_the_quest_before_reading_its_achievement()
    {
        var loaded = false;
        var bot = new Offline((key, request) =>
        {
            if (key == "quests.loadBatch")
            {
                Assert.Equal("[2566]", request["questIds"]?.ToJsonString());
                loaded = true;
                return new JsonArray(true);
            }
            return key switch
            {
                "flash.getGameObject:world.questTree.2566" when loaded => """{"QuestID":2566,"sField":"id0","iIndex":7}""",
                "flash.callGameFunction:world.getAchievement" when request["args"]?.ToJsonString() == """["world.getAchievement","id0",7]""" => "1",
                _ => null,
            };
        }).Bot();

        Assert.True(bot.Quests.IsDailyComplete(2566));
    }

    [Fact]
    public void The_player_state_is_skuas_number_for_miras_state()
    {
        int State(JsonNode? state) => Offline.Bot(new() { ["player.state"] = state }).Player.State;

        Assert.Equal(1, State("idle"));
        Assert.Equal(2, State("combat"));
        Assert.Equal(0, State("dead"));
        Assert.Equal(0, State(null));
        Assert.Equal(0, new Offline((_, _) => throw new MiraException("The game isn't loaded.")).Bot().Player.State);
    }

    [Fact]
    public void Current_class_reflects_equipment_changes_on_each_read()
    {
        var reply = """[{"sType":"Class","bEquip":1,"sName":"Mage"}]""";
        var game = new Offline((_, _) => reply);
        var player = game.Bot().Player;

        Assert.Equal("Mage", player.CurrentClass?.Name);
        reply = """[{"sType":" cLaSs ","bEquip":true,"sName":"Healer"}]""";
        Assert.Equal("Healer", player.CurrentClass?.Name);
        Assert.Equal(2, game.Calls.Count);
    }

    [Fact]
    public void Current_class_reads_the_first_equipped_class_with_its_enhancement_in_one_call()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["skua.currentClassCandidates:"] = """
                [{"sType":"Sword,Axe","bEquip":1},
                 {"sType":" +014 ","bEquip":"TrUe","ItemID":8,"CharItemID":700,"sName":"  Mage  ",
                  "iQty":0,"iLvl":6,"EnhLvl":7,"EnhPatternID":16,"ProcID":" 419 ","sMeta":"arcane"},
                 {"sType":"Class","bEquip":true,"ItemID":9}]
                """,
        });

        var item = game.Bot().Player.CurrentClass;

        Assert.NotNull(item);
        Assert.True(item.Equipped);
        Assert.Equal(ItemCategory.Class, item.Category);
        Assert.Equal((8, 700, "Mage", 0, "arcane"), (item.ID, item.CharItemID, item.Name, item.Quantity, item.Meta));
        Assert.Equal((6, 7, 16, 419), (item.Level, item.EnhancementLevel, item.EnhancementPatternID, item.ProcID));
        Assert.Single(game.Calls);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("""[{"sType":"Class","bEquip":" 1 "},{"sType":"15","bEquip":1}]""")]
    [InlineData("""[{"sType":"Class","bEquip":true,"sName":5}]""")]
    [InlineData("broken")]
    public void Current_class_is_null_for_missing_unmatched_or_unreadable_rows(string? reply)
    {
        var game = new Offline((_, _) => reply);

        Assert.Null(game.Bot().Player.CurrentClass);

        Assert.Equal("skua.currentClassCandidates", (string?)Assert.Single(game.Calls)["function"]);
    }

    [Fact]
    public void Current_class_returns_null_on_game_failure_and_propagates_cancellation()
    {
        var game = new Offline((_, _) => throw new MiraException("The game isn't loaded."));
        Assert.Null(game.Bot().Player.CurrentClass);
        Assert.Single(game.Calls);

        var cancelled = new Offline((_, _) => throw new OperationCanceledException());
        Assert.Throws<OperationCanceledException>(() => cancelled.Bot().Player.CurrentClass);
        Assert.Single(cancelled.Calls);
    }

    [Fact]
    public void The_player_is_not_loaded_when_mira_rejects_the_read()
    {
        Assert.True(Offline.Bot(new() { ["skua.isPlayerLoaded:"] = true }).Player.Loaded);
        Assert.False(new Offline((_, _) => throw new MiraException("The game isn't loaded.")).Bot().Player.Loaded);
    }

    [Theory]
    [InlineData(true, "true")]
    [InlineData(false, "false")]
    public void Login_state_takes_one_request_and_the_flash_callback_still_returns_text(bool connected, string text)
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["auth.loggedIn"] = connected,
            ["skua.isLoggedIn:"] = text,
        });
        var bot = game.Bot();

        Assert.Equal(connected, bot.Player.LoggedIn);
        var request = Assert.Single(game.Calls);
        Assert.Equal("auth", (string?)request["domain"]);
        Assert.Equal("loggedIn", (string?)request["op"]);
        Assert.Equal(text, bot.Flash.Call("isLoggedIn"));
    }

    [Fact]
    public void Drop_options_decide_what_mira_accepts_and_rejects()
    {
        var config = new JsonObject
        {
            ["enabled"] = false,
            ["acceptAc"] = false,
            ["acceptAcMemberOnly"] = false,
            ["acceptNonAc"] = false,
            ["acceptNonAcMemberOnly"] = false,
            ["rejectOthers"] = false,
        };
        var bot = new Offline((key, request) =>
        {
            if (key == "dropRegistry.configure")
                foreach (var (field, value) in request)
                    if (config.ContainsKey(field))
                        config[field] = value?.DeepClone();
            return null;
        }).Bot();
        string Config() => config.ToJsonString();

        bot.Options.AcceptACDrops = true;
        Assert.Equal("""{"enabled":true,"acceptAc":true,"acceptAcMemberOnly":true,"acceptNonAc":false,"acceptNonAcMemberOnly":false,"rejectOthers":false}""", Config());

        bot.Options.RejectAllDrops = true;
        Assert.Equal("""{"enabled":true,"acceptAc":true,"acceptAcMemberOnly":true,"acceptNonAc":false,"acceptNonAcMemberOnly":false,"rejectOthers":true}""", Config());

        bot.Options.AcceptAllDrops = true;
        Assert.False(bot.Options.RejectAllDrops);
        Assert.Equal("""{"enabled":true,"acceptAc":true,"acceptAcMemberOnly":true,"acceptNonAc":true,"acceptNonAcMemberOnly":true,"rejectOthers":false}""", Config());

        bot.Options.AcceptAllDrops = false;
        bot.Drops.RejectElse = true;
        Assert.Equal("""{"enabled":true,"acceptAc":true,"acceptAcMemberOnly":true,"acceptNonAc":false,"acceptNonAcMemberOnly":false,"rejectOthers":true}""", Config());
    }

    [Fact]
    public void A_boost_is_found_by_its_kind_and_not_by_words_in_its_name()
    {
        static JsonObject Item(int id, string name, string link) =>
            new() { ["ItemID"] = id, ["sName"] = name, ["sType"] = "ServerUse", ["sLink"] = link };
        var items = new JsonArray(
            Item(1, "Golden Gate Ticket", ""),
            Item(2, "Short XP Boost", "xpboost::20"),
            Item(3, "Gold Boost! (20 min)", "gboost::20"),
            Item(4, "Class Boost! (60 min)", "cpboost::60"));
        var bot = new Offline((key, _) => key switch
        {
            "auth.loggedIn" => true,
            "flash.getGameObject:world.myAvatar.items" => items.ToJsonString(),
            _ => null,
        }).Bot();

        Assert.Equal(2, bot.Boosts.GetBoostID(BoostType.Experience, searchBank: false));
        Assert.Equal(3, bot.Boosts.GetBoostID(BoostType.Gold, searchBank: false));
        Assert.Equal(4, bot.Boosts.GetBoostID(BoostType.Class, searchBank: false));
        Assert.Equal(0, bot.Boosts.GetBoostID(BoostType.Reputation, searchBank: false));
    }

    [Fact]
    public async Task Waiting_for_a_value_matches_an_equal_value()
    {
        var bot = Offline.Bot();
        var health = 100;

        Assert.True(bot.Wait.For(() => health, 100, 1));
        Assert.True(await bot.Wait.ForAsync(() => health, 100, 1, TestContext.Current.CancellationToken));
        Assert.False(bot.Wait.For(() => health, 50, 1));
    }

    [Fact]
    public void Closing_a_choice_returns_cancelled_instead_of_a_button()
    {
        var game = new Offline { Answer = _ => null };

        var result = game.Bot().ShowMessageBox("Use tickets?", "Mode Selector", "Select Amount", "GO FOR BROKE!", "Just crunch the numbers");

        Assert.Equal(new global::Skua.Core.Models.DialogResult("Cancel", -1), result);
        Assert.Equal(["Select Amount", "GO FOR BROKE!", "Just crunch the numbers"],
            Assert.Single(game.Asks)["choices"]!.AsArray().Select(choice => (string?)choice));
    }

    [Fact]
    public void Picking_a_choice_returns_its_text_and_position()
    {
        var game = new Offline { Answer = _ => 2 };

        var result = game.Bot().ShowMessageBox("Use tickets?", "Mode Selector", "Select Amount", "GO FOR BROKE!", "Just crunch the numbers");

        Assert.Equal(new global::Skua.Core.Models.DialogResult("Just crunch the numbers", 2), result);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Relogin_uses_auth_to_select_the_server_by_name(bool accepted)
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["auth.login"] = true,
            ["auth.connect"] = new JsonObject { ["ok"] = accepted },
        });
        var servers = game.Bot().Servers;

        Assert.Equal(accepted, servers.Relogin("Twilly"));
        Assert.Equal(["auth.logout", "auth.login", "auth.connect"],
            game.Calls.Select(call => $"{call["domain"]}.{call["op"]}"));
        Assert.Equal("Twilly", (string?)game.Calls.Last()["server"]);
        Assert.Equal(accepted ? "Twilly" : "", servers.LastName);
    }

    [Fact]
    public void Setting_the_login_to_the_tabs_own_account_succeeds_and_another_account_is_refused()
    {
        var bot = Offline.Bot(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObjectS:loginInfo.strUsername"] = "\"Hero\"",
            ["flash.getGameObjectS:loginInfo.strPassword"] = "\"hunter2\"",
        });

        bot.Servers.SetLoginInfo("hero", "hunter2");
        Assert.Throws<NotSupportedException>(() => bot.Servers.SetLoginInfo("Villain", "hunter2"));
        Assert.Throws<NotSupportedException>(() => bot.Servers.SetLoginInfo("Hero", "wrong"));
    }

    [Fact]
    public void A_stopped_run_sends_no_more_requests()
    {
        var game = new Recorder();
        using var run = new CancellationTokenSource();
        var mira = new Mira.Skua.Bot.Game(game, run.Token);
        run.Cancel();

        Assert.ThrowsAny<OperationCanceledException>(() => mira.Send(Bot.Request.PlayerMember()));
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void A_handler_thread_with_no_handlers_does_not_allocate_as_time_passes()
    {
        var handlers = new Mira.Skua.Bot.Handlers();
        long bytes = 0;
        var worker = new Thread(() =>
        {
            using (var warm = new CancellationTokenSource(50))
                handlers.Run(null!, warm.Token);
            using var stop = new CancellationTokenSource(500);
            var before = GC.GetAllocatedBytesForCurrentThread();
            handlers.Run(null!, stop.Token);
            bytes = GC.GetAllocatedBytesForCurrentThread() - before;
        })
        { IsBackground = true };
        worker.Start();
        Assert.True(worker.Join(TimeSpan.FromSeconds(3)));
        Assert.InRange(bytes, 0, 2048);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void A_new_handler_runs_after_its_own_ticks_even_if_another_is_due_later(bool hasLaterHandler)
    {
        var handlers = new Mira.Skua.Bot.Handlers();
        var later = hasLaterHandler ? handlers.RegisterHandler(3000, _ => false) : null;
        using var stop = new CancellationTokenSource();
        using var ran = new ManualResetEventSlim();
        var thread = new Thread(() => handlers.Run(null!, stop.Token)) { IsBackground = true };
        thread.Start();
        try
        {
            Thread.Sleep(100);
            long elapsed = 0;
            var clock = Stopwatch.StartNew();
            handlers.RegisterHandler(5, _ =>
            {
                elapsed = clock.ElapsedMilliseconds;
                ran.Set();
                return false;
            });
            Assert.True(ran.Wait(TimeSpan.FromSeconds(5), TestContext.Current.CancellationToken));
            Assert.True(elapsed >= 95, $"ran after {elapsed} ms");
        }
        finally
        {
            stop.Cancel();
            thread.Join(TimeSpan.FromSeconds(1));
        }
        Assert.False(thread.IsAlive);
        if (later is not null)
            Assert.True(handlers.Remove(later));
        Assert.Empty(handlers.CurrentHandlers);
    }

    [Fact]
    public void Replacing_the_last_active_handler_preserves_the_tick_interval()
    {
        var handlers = new Mira.Skua.Bot.Handlers();
        using var stop = new CancellationTokenSource();
        using var first = new ManualResetEventSlim();
        using var replacement = new ManualResetEventSlim();
        long last = 0;
        TimeSpan interval = default;
        var active = handlers.RegisterHandler(0, _ =>
        {
            Volatile.Write(ref last, Stopwatch.GetTimestamp());
            first.Set();
            return true;
        });
        var worker = new Thread(() => handlers.Run(null!, stop.Token)) { IsBackground = true };
        worker.Start();
        try
        {
            Assert.True(first.Wait(TimeSpan.FromSeconds(3), TestContext.Current.CancellationToken));
            Assert.True(SpinWait.SpinUntil(() => (worker.ThreadState & System.Threading.ThreadState.WaitSleepJoin) != 0, 3000));
            handlers.Remove(active);
            handlers.RegisterHandler(0, _ =>
            {
                interval = Stopwatch.GetElapsedTime(Volatile.Read(ref last));
                replacement.Set();
                return false;
            });
            Assert.True(replacement.Wait(TimeSpan.FromSeconds(3), TestContext.Current.CancellationToken));
            Assert.True(interval.TotalMilliseconds >= 15, $"handlers ran {interval.TotalMilliseconds} ms apart");
        }
        finally
        {
            stop.Cancel();
            Assert.True(worker.Join(TimeSpan.FromSeconds(1)));
        }
    }

    [Fact]
    public void Stopping_handlers_can_return_while_a_script_is_comparing_handlers()
    {
        var handlers = new Mira.Skua.Bot.Handlers();
        using var stop = new CancellationTokenSource();
        using var running = new ManualResetEventSlim();
        using var comparing = new ManualResetEventSlim();
        using var releaseComparison = new ManualResetEventSlim();
        var heldUntilExit = false;
        var removalStarted = false;
        handlers.RegisterHandler(0, _ =>
        {
            running.Set();
            stop.Token.WaitHandle.WaitOne(TimeSpan.FromSeconds(5));
            return true;
        });
        var worker = new Thread(() => handlers.Run(null!, stop.Token)) { IsBackground = true };
        worker.Start();
        var removal = new Thread(() => handlers.Remove([new ComparingHandler(() =>
        {
            comparing.Set();
            heldUntilExit = releaseComparison.Wait(TimeSpan.FromSeconds(3), CancellationToken.None);
        })]))
        { IsBackground = true };
        try
        {
            Assert.True(running.Wait(TimeSpan.FromSeconds(3), TestContext.Current.CancellationToken));
            removal.Start();
            removalStarted = true;
            Assert.True(comparing.Wait(TimeSpan.FromSeconds(3), TestContext.Current.CancellationToken));
            stop.Cancel();
            Assert.True(worker.Join(TimeSpan.FromSeconds(1)));
        }
        finally
        {
            releaseComparison.Set();
            stop.Cancel();
            var removalStopped = !removalStarted || removal.Join(TimeSpan.FromSeconds(3));
            var workerStopped = worker.Join(TimeSpan.FromSeconds(1));
            Assert.True(removalStopped);
            Assert.True(workerStopped);
        }
        Assert.True(heldUntilExit);
    }

    private sealed class ComparingHandler(Action compare) : IHandler
    {
        public Func<IScriptInterface, bool> Function => _ => true;
        public string Name => "other";
        public int Ticks => 0;
        public override int GetHashCode() => 0;
        public override bool Equals(object? obj)
        {
            compare();
            return ReferenceEquals(this, obj);
        }
    }

    private sealed class Recorder : Mira.Skua.Protocol.IConnection
    {
        public List<byte[]> Calls { get; } = [];
        public CancellationToken Stopping => CancellationToken.None;
        public ArraySegment<byte> Call(byte[] request, CancellationToken cancel, ReplyBuffer? buffer)
        {
            Calls.Add(request);
            return default;
        }
        public byte[]? Ask(byte[] dialog, CancellationToken cancel) => null;
        public void Log(string level, string text) { }
    }
}
