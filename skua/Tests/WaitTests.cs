using System.Diagnostics;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Models;

namespace Mira.Skua.Tests;

public class WaitTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Each_built_in_predicate_takes_one_request_per_phase(bool ready)
    {
        foreach (var method in typeof(IScriptWait).GetMethods())
        {
            if (!method.Name.StartsWith("For") || method.Name is nameof(IScriptWait.ForBankLoad)
                or nameof(IScriptWait.ForItemBuy) or nameof(IScriptWait.ForItemSell))
                continue;
            var parameters = method.GetParameters();
            if (parameters.Any(parameter => typeof(Delegate).IsAssignableFrom(parameter.ParameterType)))
                continue;

            var game = new Offline((key, _) => key switch
            {
                "flash.getGameObject:world.questTree" when method.Name == nameof(IScriptWait.ForQuestLoad) && parameters.Length == 3 => "{}",
                "skua.wait" or "player.waitForCombatExit" => ready,
                _ => throw new InvalidOperationException($"{method} requested {key}"),
            });
            object?[] arguments = parameters.Select(parameter => parameter.HasDefaultValue ? parameter.DefaultValue
                : parameter.ParameterType == typeof(string) ? "Test" : Activator.CreateInstance(parameter.ParameterType)).ToArray();
            Assert.Equal(ready, method.Invoke(game.Bot().Wait, arguments));
            int phases = ready && method.Name == nameof(IScriptWait.ForMapLoad) ? 2 : 1;
            int setup = method.Name == nameof(IScriptWait.ForQuestLoad) && parameters.Length == 3 ? 1 : 0;
            Assert.Equal(phases + setup, game.Calls.Count);
        }
    }

    [Theory]
    [InlineData(5, 20, false, 100L)]
    [InlineData(1, 100, true, 1500L)]
    [InlineData(0, 10, false, null)]
    [InlineData(-1, 10, false, null)]
    [InlineData(10, 0, false, 0L)]
    [InlineData(int.MaxValue, 10, false, 21474836470L)]
    public void Combat_exit_sends_one_wait_with_the_configured_duration(int checks, int sleep, bool useOverride, long? expected)
    {
        var game = new Offline((key, _) => key == "player.waitForCombatExit" ? false : throw new InvalidOperationException(key));
        var wait = game.Bot().Wait;
        wait.WAIT_SLEEP = sleep;
        wait.OverrideTimeout = useOverride;
        Assert.False(wait.ForCombatExit(timeout: checks));
        Assert.Equal(expected, Assert.Single(game.Calls)["timeoutMs"]?.GetValue<long>());
    }

    [Fact]
    public async Task Each_retry_runs_the_callback_then_sleeps_before_the_final_check()
    {
        var wait = Offline.Bot().Wait;
        Assert.Equal(100, wait.WAIT_SLEEP);
        Assert.False(wait.OverrideTimeout);
        Assert.Equal((15, 10, 40, 14, 25, 15, 14), (wait.PlayerActionTimeout, wait.DropActionTimeout,
            wait.GameActionTimeout, wait.ItemActionTimeout, wait.MapActionTimeout, wait.MonsterActionTimeout, wait.QuestActionTimeout));

        var checks = new List<long>();
        var elapsed = Stopwatch.StartNew();
        var retries = 0;
        bool Check()
        {
            Assert.Equal(checks.Count, retries);
            checks.Add(elapsed.ElapsedMilliseconds);
            return false;
        }

        Assert.False(wait.ForTrue(Check, () => retries++, timeout: 2, sleepOverride: 10));
        Assert.Equal(3, checks.Count);
        Assert.True(checks[2] - checks[0] >= 18);
        wait.WAIT_SLEEP = 1;
        checks.Clear();
        retries = 0;
        Assert.False(await wait.ForTrueAsync(Check, () => retries++, timeout: 2, token: TestContext.Current.CancellationToken));
        Assert.Equal(3, checks.Count);
        foreach (var timeout in new[] { 0, -1 })
        {
            retries = 0;
            Assert.True(wait.ForTrue(() => retries == 3, () => retries++, timeout));
        }
        Assert.False(wait.For(() => "Hero", "hero", 1));
    }

    [Fact]
    public async Task Retry_can_change_the_upcoming_default_delay()
    {
        var wait = Offline.Bot().Wait;
        var elapsed = new Stopwatch();
        void Retry()
        {
            wait.WAIT_SLEEP = 40;
            elapsed.Restart();
        }
        wait.WAIT_SLEEP = 0;
        Assert.False(wait.ForTrue(() => false, Retry, 1));
        Assert.True(elapsed.ElapsedMilliseconds >= 38);
        wait.WAIT_SLEEP = 0;
        Assert.False(await wait.ForTrueAsync(() => false, Retry, 1, token: TestContext.Current.CancellationToken));
        Assert.True(elapsed.ElapsedMilliseconds >= 38);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Either_the_run_or_a_separate_token_interrupts_pending_delays(bool stopRun)
    {
        var bot = Offline.Bot();
        using var cancel = new CancellationTokenSource();
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var sync = Task.Run(() => bot.Wait.ForTrue(() => false, started.SetResult, 60000, cancel.Token),
            TestContext.Current.CancellationToken);
        var pending = bot.Wait.ForTrueAsync(() => false, 1, 60000, cancel.Token).AsTask();
        var defaultToken = bot.Wait.ForTrueAsync(() => false, 1, 60000).AsTask();
        await started.Task.WaitAsync(TimeSpan.FromSeconds(5), TestContext.Current.CancellationToken);
        if (stopRun)
            bot.Stop();
        else
            cancel.Cancel();
        Assert.True(await sync.WaitAsync(TimeSpan.FromSeconds(5), TestContext.Current.CancellationToken));
        Assert.False(await pending.WaitAsync(TimeSpan.FromSeconds(5), TestContext.Current.CancellationToken));
        if (!stopRun)
        {
            Assert.False(defaultToken.IsCompleted);
            bot.Stop();
        }
        Assert.False(await defaultToken.WaitAsync(TimeSpan.FromSeconds(5), TestContext.Current.CancellationToken));
    }

    [Fact]
    public async Task Cancellation_before_a_retry_and_during_an_async_delay_have_distinct_results()
    {
        var bot = Offline.Bot();
        var wait = bot.Wait;
        using var stop = new CancellationTokenSource();
        var checks = 0;
        Assert.True(wait.ForTrue(() => ++checks > 2, stop.Cancel, 1, stop.Token));
        Assert.Equal(1, checks);
        Assert.True(await wait.ForTrueAsync(() => false, 1, token: stop.Token));
        using var cancel = new CancellationTokenSource();
        Assert.False(await wait.ForTrueAsync(() => false, cancel.Cancel, 2, token: cancel.Token));
        Assert.Throws<InvalidOperationException>(() => wait.ForTrue(() => throw new InvalidOperationException(), 1));
        Assert.False(await wait.ForTrueAsync(() => throw new InvalidOperationException(), 1, token: TestContext.Current.CancellationToken));
        checks = 0;
        Assert.True(wait.ForTrue(() => ++checks > 2, () => bot.Stop(), 1));
        Assert.Equal(2, checks);
        Assert.True(wait.ForTrue(() => false, 1));
        Assert.ThrowsAny<OperationCanceledException>(() => wait.ForCombatExit());
    }

    [Fact]
    public void The_destination_must_match_before_the_map_finishes_loading()
    {
        var game = new Offline((key, call) => key == "skua.wait" && (string?)call["condition"]?["map"] == "TOWN");
        var wait = game.Bot().Wait;
        wait.WAIT_SLEEP = 8;
        wait.OverrideTimeout = true;
        wait.MapActionTimeout = 3;
        Assert.False(wait.ForMapLoad("TOWN-123", 1));
        Assert.Equal(["mapName", "mapLoaded"], game.Calls.Select(call => (string?)call["condition"]?["kind"]));
        Assert.All(game.Calls, call => Assert.Equal(24, (long?)call["timeoutMs"]));
        game.Calls.Clear();
        Assert.False(wait.ForMapLoad("township", 1));
        Assert.Equal("township", (string?)Assert.Single(game.Calls)["condition"]?["map"]);
    }

    [Fact]
    public void Actions_observe_their_cooldown_until_the_lock_expires()
    {
        var since = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        var game = new Offline((key, _) => key switch
        {
            "player.state" => "idle",
            "flash.getGameObject:world.lock.tfer" => $$"""{"ts":{{since}},"cd":120000}""",
            _ => null,
        });
        var wait = game.Bot().Wait;
        Assert.False(wait.IsActionAvailable(GameActions.Transfer));
        since -= 121000;
        Assert.True(wait.IsActionAvailable("tfer"));
        Assert.Equal(4, game.Calls.Count);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Scheduled_work_outlives_the_wait_that_started_it(bool asynchronous)
    {
        using var stop = new CancellationTokenSource();
        var game = new Offline(new Dictionary<string, JsonNode?> { ["player.member"] = true });
        var bot = game.Bot();
        var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        Task? scheduled = null;
        bool Check()
        {
            scheduled = bot.Schedule(0, async self =>
            {
                await resume.Task;
                var attempts = 0;
                Assert.True(self.Wait.ForTrue(() => ++attempts == 2 && self.Player.IsMember, 1, 0));
                Assert.Equal(2, attempts);
            });
            return true;
        }
        if (asynchronous)
            Assert.True(await bot.Wait.ForTrueAsync(Check, 1, token: stop.Token));
        else
            Assert.True(bot.Wait.ForTrue(Check, null, 0, stop.Token));
        stop.Cancel();
        resume.SetResult();
        Assert.NotNull(scheduled);
        await scheduled.WaitAsync(TimeSpan.FromSeconds(3), TestContext.Current.CancellationToken);
        Assert.Single(game.Calls);
    }

    [Fact]
    public async Task A_captured_continuation_can_make_calls_after_its_wait_is_cancelled()
    {
        using var stop = new CancellationTokenSource();
        var bot = Offline.Bot(new Dictionary<string, JsonNode?> { ["player.member"] = true });
        var resume = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        async Task<bool> CheckAsync()
        {
            await resume.Task;
            return !bot.Wait.ForItemBuy(0) && bot.Player.IsMember;
        }

        Task<bool>? check = null;
        Assert.True(bot.Wait.ForTrue(() =>
        {
            check = CheckAsync();
            stop.Cancel();
            return false;
        }, null, 0, stop.Token));
        resume.SetResult();
        Assert.NotNull(check);
        Assert.True(await check);
    }

    [Fact]
    public void A_scheduled_callback_is_independent_even_while_its_parent_wait_is_active()
    {
        using var stop = new CancellationTokenSource();
        var game = new Offline(new Dictionary<string, JsonNode?> { ["player.member"] = true });
        var bot = game.Bot();
        bool Check()
        {
            bot.Schedule(0, self =>
            {
                stop.Cancel();
                Assert.True(self.Player.IsMember);
            }).GetAwaiter().GetResult();
            return true;
        }
        Assert.True(bot.Wait.ForTrue(Check, null, 0, stop.Token));
        Assert.Single(game.Calls);
    }

    [Theory]
    [InlineData("relogin", false)]
    [InlineData("fallback", true)]
    [InlineData("packet", false)]
    [InlineData("client", true)]
    public void Background_requests_ignore_the_parent_wait_but_observe_their_own_cancellation(string operation, bool shutdown)
    {
        using var wait = new CancellationTokenSource();
        using var work = new CancellationTokenSource();
        Action cancel = work.Cancel;
        var connection = new Offline((_, _, token) =>
        {
            wait.Cancel();
            Assert.False(token.IsCancellationRequested);
            cancel();
            token.ThrowIfCancellationRequested();
            throw new InvalidOperationException("The request was still pending.");
        });
        var bot = connection.Bot();
        if (shutdown)
            cancel = () => bot.Stop();
        Assert.True(bot.Wait.ForTrue(() =>
        {
            Task task = operation switch
            {
                "relogin" => bot.Servers.EnsureRelogin("Twilly", work.Token),
                "fallback" => bot.Servers.EnsureRelogin(work.Token),
                "packet" => bot.Send.PacketSpam("test", "String", 60000, work.Token),
                "client" => bot.Send.ClientPacketSpam("test", "str", 60000, work.Token),
                _ => throw new ArgumentOutOfRangeException(nameof(operation)),
            };
            Assert.ThrowsAny<OperationCanceledException>(() => task.GetAwaiter().GetResult());
            return true;
        }, null, 0, wait.Token));
        Assert.Single(connection.Calls);
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    public async Task Cancelling_a_wait_interrupts_its_pending_predicate_without_stopping_other_calls(bool asynchronous, bool nested)
    {
        using var stop = new CancellationTokenSource();
        using var pending = new ManualResetEventSlim();
        var limit = TimeSpan.FromSeconds(3);
        var game = new Offline((key, _, token) =>
        {
            if (key == "player.member")
                return true;
            pending.Set();
            token.WaitHandle.WaitOne(limit);
            token.ThrowIfCancellationRequested();
            return "idle";
        });
        var bot = game.Bot();
        var work = Task.Run(async () =>
        {
            var attempts = 0;
            bool Playing() => ++attempts > 1 && bot.Player.Playing;
            if (nested)
                Assert.True(bot.Wait.ForTrue(() => bot.Wait.ForTrueAsync(Playing, 1, 1).GetAwaiter().GetResult(), null, 1, stop.Token));
            else if (asynchronous)
                Assert.False(await bot.Wait.ForTrueAsync(Playing, 1, 1, stop.Token));
            else
                Assert.True(bot.Wait.ForTrue(Playing, null, 1, stop.Token));
            Assert.Equal(2, attempts);
            Assert.True(bot.Player.IsMember);
        }, TestContext.Current.CancellationToken);
        try
        {
            Assert.True(pending.Wait(limit, TestContext.Current.CancellationToken));
            stop.Cancel();
            Assert.True(bot.Player.IsMember);
            await work.WaitAsync(TimeSpan.FromSeconds(1), TestContext.Current.CancellationToken);
            Assert.Equal(3, game.Calls.Count);
        }
        finally
        {
            bot.Stop();
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Cancelling_a_wait_interrupts_combat_after_an_await_in_its_predicate(bool asynchronous)
    {
        using var stop = new CancellationTokenSource();
        var pending = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var limit = TimeSpan.FromSeconds(3);
        var game = new Offline((_, _, token) =>
        {
            pending.SetResult();
            token.WaitHandle.WaitOne(limit);
            token.ThrowIfCancellationRequested();
            return false;
        });
        var bot = game.Bot();
        async Task<bool> CheckAsync()
        {
            var checks = 0;
            await bot.Wait.ForTrueAsync(() => ++checks == 2, 1, 1);
            return bot.Wait.ForCombatExit(-1);
        }
        bool Check() => CheckAsync().GetAwaiter().GetResult();

        var work = Task.Run(async () => asynchronous
            ? await bot.Wait.ForTrueAsync(Check, 1, token: stop.Token)
            : bot.Wait.ForTrue(Check, null, 0, stop.Token), TestContext.Current.CancellationToken);
        try
        {
            await pending.Task.WaitAsync(limit, TestContext.Current.CancellationToken);
            stop.Cancel();
            Assert.Equal(!asynchronous, await work.WaitAsync(TimeSpan.FromSeconds(1), TestContext.Current.CancellationToken));
            Assert.Equal("waitForCombatExit", (string?)Assert.Single(game.Calls)["op"]);
            Assert.False(bot.ShouldExit);
        }
        finally
        {
            bot.Stop();
        }
    }

    [Fact]
    public void An_explicit_cleanup_token_overrides_a_cancelled_wait()
    {
        using var wait = new CancellationTokenSource();
        using var cleanup = new CancellationTokenSource();
        var connection = new Offline();
        var game = new Bot.Game(connection, TestContext.Current.CancellationToken);
        using var scope = game.ScopeCalls(wait.Token);
        wait.Cancel();

        game.Request("dropRegistry", "unregister", null, cleanup.Token);
        cleanup.Cancel();
        Assert.ThrowsAny<OperationCanceledException>(() => game.Request("dropRegistry", "unregister", null, cleanup.Token));
        Assert.Single(connection.Calls);
    }

    [Theory]
    [InlineData("player.member", 1)]
    [InlineData("player.waitForCombatExit", 1)]
    [InlineData("skua.wait", 1)]
    [InlineData("dropRegistry.unregister", 2)]
    [InlineData("questRegistry.unregister", 3)]
    [InlineData("combat.hunt", 2)]
    [InlineData("combat.attack", 1)]
    [InlineData("combat.cancelAutoAttack", 1)]
    [InlineData("combat.cancelTarget", 1)]
    public async Task Script_shutdown_interrupts_a_pending_call_after_its_parent_wait_returns(string operation, int calls)
    {
        using var stop = new CancellationTokenSource();
        using var pending = new ManualResetEventSlim();
        var limit = TimeSpan.FromSeconds(3);
        var game = new Offline((key, _, token) =>
        {
            if (key == "skua.getMonsters:")
                return """[{"MonMapID":1}]""";
            if (key != operation)
                return null;
            pending.Set();
            token.WaitHandle.WaitOne(limit);
            token.ThrowIfCancellationRequested();
            return false;
        });
        var bot = game.Bot();
        Action request = operation switch
        {
            "player.member" => () => _ = bot.Player.IsMember,
            "player.waitForCombatExit" => () => bot.Wait.ForCombatExit(-1),
            "skua.wait" => () => bot.Wait.ForMonsterDeath(),
            "dropRegistry.unregister" => () => { bot.Drops.Add(1); bot.Drops.Clear(); },
            "questRegistry.unregister" => () => { bot.Quests.RegisterQuests(1); bot.Quests.UnregisterAllQuests(); },
            "combat.hunt" => () => bot.Hunt.Monster(1),
            "combat.attack" => () => bot.Combat.Attack("Bat"),
            "combat.cancelAutoAttack" => bot.Combat.CancelAutoAttack,
            "combat.cancelTarget" => bot.Combat.CancelTarget,
            _ => throw new ArgumentOutOfRangeException(nameof(operation)),
        };
        Task? child = null;
        Assert.True(bot.Wait.ForTrue(() =>
        {
            child = Task.Run(request, TestContext.Current.CancellationToken);
            Assert.True(pending.Wait(limit, TestContext.Current.CancellationToken));
            return true;
        }, null, 0, stop.Token));

        Assert.NotNull(child);
        bot.Stop();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => child.WaitAsync(TimeSpan.FromSeconds(1), TestContext.Current.CancellationToken));
        Assert.Equal(calls, game.Calls.Count);
    }

    [Fact]
    public async Task Script_shutdown_interrupts_a_jump_delay_after_its_parent_wait_returns()
    {
        using var wait = new CancellationTokenSource();
        Thread? jumping = null;
        var bot = new Offline((key, _) =>
        {
            if (key == "skua.jumpCorrectRoom:Den")
                Volatile.Write(ref jumping, Thread.CurrentThread);
            return null;
        }).Bot();
        bot.Options.ActionDelay = 60_000;
        Task? child = null;
        Assert.True(bot.Wait.ForTrue(() =>
        {
            child = Task.Run(() => bot.Map.Jump("Den", "Left"), TestContext.Current.CancellationToken);
            Assert.True(SpinWait.SpinUntil(() => Volatile.Read(ref jumping)?.ThreadState.HasFlag(System.Threading.ThreadState.WaitSleepJoin) == true,
                TimeSpan.FromSeconds(3)));
            return true;
        }, null, 0, wait.Token));

        Assert.NotNull(child);
        bot.Stop();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => child.WaitAsync(TimeSpan.FromSeconds(1), TestContext.Current.CancellationToken));
    }

    [Fact]
    public async Task Script_shutdown_interrupts_an_async_wait_that_outlives_its_parent()
    {
        using var stop = new CancellationTokenSource();
        var bot = Offline.Bot();
        Task<bool>? child = null;
        Assert.True(bot.Wait.ForTrue(() =>
        {
            child = bot.Wait.ForTrueAsync(() => false, 1, 60_000).AsTask();
            return true;
        }, null, 0, stop.Token));

        Assert.NotNull(child);
        stop.Cancel();
        Assert.False(child.IsCompleted);
        bot.Stop();
        Assert.False(await child.WaitAsync(TimeSpan.FromSeconds(3), TestContext.Current.CancellationToken));
    }

    [Fact]
    public void Action_names_preserve_script_spelling_and_use_game_keys_for_enums()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["player.state"] = "idle",
            ["flash.getGameObject:world.lock.tfer"] = "{}",
            ["flash.getGameObject:world.lock.LoadShop"] = "{}",
        });
        var wait = game.Bot().Wait;
        Assert.True(wait.IsActionAvailable(GameActions.Transfer));
        Assert.True(wait.IsActionAvailable("LoadShop"));
        Assert.False(wait.IsActionAvailable(GameActions.LoadShop));
        Assert.Throws<KeyNotFoundException>(() => wait.IsActionAvailable((GameActions)999));
        Assert.Throws<KeyNotFoundException>(() => wait.ForActionCooldown((GameActions)999));
    }

    [Fact]
    public void Successful_item_and_bank_replies_are_remembered_once_per_kind()
    {
        var game = new Offline();
        var bot = game.Bot();
        var wait = bot.Wait;
        wait.WAIT_SLEEP = 1;
        var bought = new List<int>();
        bot.Events.ItemBought += bought.Add;
        void Send(string command, int success = 1) => bot.EventSource.Extension(JObject.Parse(
            $$"""{"params":{"type":"json","dataObj":{"cmd":"{{command}}","bitSuccess":{{success}},"CharItemID":7} } }"""));

        var purchase = JObject.Parse("""{"params":{"type":"json","dataObj":{"cmd":"buyItem","bitSuccess":1}}}""");
        bot.EventSource.Extension(purchase);
        Assert.False(wait.ForItemBuy(0));
        foreach (var id in new object?[] { null, "bad", true, 1.5, 0, -1, 2147483648L })
        {
            purchase["params"]!["dataObj"]!["CharItemID"] = new JValue(id);
            bot.EventSource.Extension(purchase);
            Assert.False(wait.ForItemBuy(0));
        }
        Send("buyItem", 0);
        Assert.False(wait.ForItemBuy(1));
        Send("loadBank");
        Send("sellItem");
        Send("buyItem");
        purchase["params"]!["dataObj"]!["CharItemID"] = "8";
        bot.EventSource.Extension(purchase);
        Assert.Equal([7, 8], bought);
        bot.Events.ClearHandlers();
        Assert.True(wait.ForItemBuy(1));
        Assert.False(wait.ForItemBuy(1));
        Assert.True(wait.ForItemSell(1));
        Assert.False(wait.ForItemSell(1));
        Assert.True(wait.ForBankLoad(1));
        Assert.False(wait.ForBankLoad(1));
        Assert.False(wait.ForItemSell(0));
        bot.Stop();
        Assert.False(wait.ForItemBuy(1));
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void Quest_range_counts_the_tree_once_before_waiting_and_ignores_the_quest_override()
    {
        var game = new Offline((key, _) => key switch
        {
            "flash.getGameObject:world.questTree" => """{"12":{"QuestID":12},"15":{"QuestID":15}}""",
            "skua.wait" => true,
            _ => throw new InvalidOperationException(key),
        });
        var wait = game.Bot().Wait;
        wait.OverrideTimeout = true;
        Assert.True(wait.ForQuestLoad(10, 12, 3));
        Assert.Collection(game.Calls,
            read => Assert.Equal("world.questTree", (string?)read["args"]?[0]),
            call =>
            {
                Assert.Equal(300, (long?)call["timeoutMs"]);
                Assert.True(JsonNode.DeepEquals(JsonNode.Parse("""{"kind":"questRange","startId":10,"endId":12,"initial":2}"""), call["condition"]));
            });
    }

    [Fact]
    public void Waits_send_one_request_with_the_original_timeout_and_condition()
    {
        var game = new Offline((key, _) => key == "skua.wait" ? false : throw new InvalidOperationException(key));
        var wait = game.Bot().Wait;
        wait.WAIT_SLEEP = 103;
        void Check(bool result, long? duration, string expected)
        {
            Assert.False(result);
            Assert.True(game.Calls.TryDequeue(out var call));
            Assert.Equal(duration, call["timeoutMs"]?.GetValue<long>());
            Assert.True(JsonNode.DeepEquals(JsonNode.Parse(expected), call["condition"]));
            Assert.Empty(game.Calls);
        }

        Check(wait.ForFullyRested(), null, """{"kind":"fullyRested"}""");
        Check(wait.ForPlayerPosition(10, 21, 3), 309, """{"kind":"playerPosition","x":10,"y":21,"intervalMs":103}""");
        Check(wait.ForCellChange("Enter"), 2575, """{"kind":"cellChange","name":"Enter","intervalMs":103}""");
        Check(wait.ForActionCooldown(GameActions.DoIA, 1), 103, """{"kind":"actionCooldown","action":"doIA","intervalMs":103}""");
        Check(wait.ForMonsterSpawn(" wisp ", 2), 206, """{"kind":"monsterSpawn","query":" wisp ","intervalMs":103}""");
        Check(wait.ForItemEquip("Hat", 2), 206, """{"kind":"itemEquip","query":"Hat"}""");
        Check(wait.ForBankToInventory(7, 3), 153, """{"kind":"transfer","query":7,"house":false,"present":true}""");
        Check(wait.ForHouseInventoryToBank("Chair", 3), 309, """{"kind":"transfer","query":"Chair","house":true,"present":false}""");
        Check(wait.ForMonsterDeath(), null, """{"kind":"monsterDeath"}""");
        Check(wait.ForQuestAccept(12), 714, """{"kind":"quest","questId":12,"inProgress":true}""");
        Check(wait.ForDrop("ORE", 1), 103, """{"kind":"drop","query":"ORE","present":true}""");
        Check(wait.ForPickup(8, 0), null, """{"kind":"drop","query":{"itemId":8},"present":false}""");
        wait.OverrideTimeout = true;
        wait.MapActionTimeout = 4;
        Check(wait.ForCellChange("Den"), 412, """{"kind":"cellChange","name":"Den","intervalMs":103}""");
        Check(wait.ForActionCooldown("Custom", 1), 4120, """{"kind":"actionCooldown","action":"Custom","intervalMs":103}""");
        Check(wait.ForSkillCooldown(2, 1), 103, """{"kind":"skillCooldown","skill":2,"intervalMs":103}""");
        Check(wait.ForPlayerPosition(1, 2, 1), 1545, """{"kind":"playerPosition","x":1,"y":2,"intervalMs":103}""");
        Check(wait.ForMonsterSpawn(8, 1), 1545, """{"kind":"monsterSpawn","query":8,"intervalMs":103}""");
        Check(wait.ForQuestLoad(12, timeout: 3), 309, """{"kind":"questLoad","questId":12}""");
        Check(wait.ForItemEquip(5, 1), 1442, """{"kind":"itemEquip","query":5}""");
        Check(wait.ForInventoryToBank("Ink", 1), 714, """{"kind":"transfer","query":"Ink","house":false,"present":false}""");
        Check(wait.ForBankToHouseInventory("Chair", 1), 714, """{"kind":"transfer","query":"Chair","house":true,"present":true}""");
        Check(wait.ForHouseInventoryToBank(5, 1), 1442, """{"kind":"transfer","query":5,"house":true,"present":false}""");
        Check(wait.ForMonsterDeath(2), 40, """{"kind":"monsterDeath"}""");
        Check(wait.ForQuestComplete(5, 1), 714, """{"kind":"quest","questId":5,"inProgress":false}""");
        Check(wait.ForDrop(7, 1), 1030, """{"kind":"drop","query":{"itemId":7},"present":true}""");
        Check(wait.ForPickup("*", 1), 1030, """{"kind":"drop","query":"*","present":false}""");
        wait.WAIT_SLEEP = -100;
        Check(wait.ForMonsterDeath(2), 0, """{"kind":"monsterDeath"}""");
        Check(wait.ForMonsterDeath(-1), null, """{"kind":"monsterDeath"}""");
    }

    [Theory]
    [InlineData(100)]
    [InlineData(1)]
    public void A_loader_reload_ends_the_wait(int sleep)
    {
        var game = new Offline((_, _) => throw new MiraException("The loader is not ready."));
        var wait = game.Bot().Wait;
        wait.WAIT_SLEEP = sleep;
        Assert.True(wait.ForMonsterDeath(2));
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Waits_keep_the_error_and_cancellation_behavior_of_their_predicates()
    {
        var bot = new Offline((_, _) => throw new MiraException("The loader is not ready.")).Bot();
        Assert.True(bot.Wait.ForMonsterSpawn("Wisp"));
        Assert.Throws<MiraException>(() => bot.Wait.ForSkillCooldown(6));
        Assert.Throws<MiraException>(() => bot.Wait.ForMapLoad("Town"));
        bot.Stop();
        Assert.ThrowsAny<OperationCanceledException>(() => bot.Wait.ForMonsterSpawn("Wisp"));
    }

    [Fact]
    public void Zero_delay_preserves_the_final_check()
    {
        var checks = 0;
        var game = new Offline((_, request) =>
        {
            Assert.Equal(0, request["timeoutMs"]!.GetValue<long>());
            return ++checks == 3;
        });
        var wait = game.Bot().Wait;
        wait.WAIT_SLEEP = 1;
        Assert.True(wait.ForMonsterDeath(2));
        Assert.Equal(3, game.Calls.Count);
    }
}
