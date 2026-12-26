using System.Collections.Concurrent;
using System.Diagnostics;
using CommunityToolkit.Mvvm.Messaging;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;
using Skua.Core.Interfaces;
using Skua.Core.Messaging;
using Skua.Core.Models.Skills;
using Skua.Core.Skills;

namespace Mira.Skua.Tests;

public class SkillServiceTests
{
    private static readonly TimeSpan Limit = TimeSpan.FromSeconds(3);

    [Fact]
    public void A_timeout_keeps_the_unit_the_script_chose()
    {
        var skills = Offline.Bot().Skills;
        Assert.Equal(100, skills.SkillInterval);
        Assert.Equal(-1, skills.SkillTimeoutMs);
        skills.LoadAdvanced("2", 3, SkillUseMode.WaitForCooldown);
        skills.SkillInterval = 25;
        Assert.Equal(75, skills.SkillTimeoutMs);
        skills.SkillTimeoutMs = 76;
        Assert.Equal(4, skills.SkillTimeout);
        skills.SkillInterval = 50;
        Assert.Equal(76, skills.SkillTimeoutMs);
        Assert.Equal(2, skills.SkillTimeout);
        skills.SkillTimeout = int.MaxValue;
        Assert.Equal(int.MaxValue, skills.SkillTimeoutMs);
        skills.SkillTimeoutMs = 0;
        Assert.Equal(0, skills.SkillTimeout);
    }

    [Fact]
    public void Class_selection_preserves_file_milliseconds_and_falls_back_to_the_first_matching_class()
    {
        var game = new Offline((key, _) => key switch
        {
            "skua.findItemsByName:world.myAvatar.items" => """[{"ItemID":23,"sName":"Nova","bEquip":1,"sType":"Class"}]""",
            "skua.wait" => true,
            _ => null,
        });
        using var run = new CancellationTokenSource();
        var client = new Game(game, run.Token);
        var bot = new MiraBot(client, new Status("Test.cs", "Test.dll", run), new ScriptOptions([]), new Dialogs(client));
        var rotations = new AdvancedSkills("unused")
        {
            LoadedSkills = [
                new("Nova", "3S | 2", 3, "Solo", "WaitForCooldown", true) { SkillTimeoutMs = 171 },
                new("Nova", "1", 4, "Base"),
                new("Generic", "3", 6, "Base"),
            ]
        };
        IScriptSkill skills = new Bot.Members.Skills(bot, rotations, client);
        skills.SkillInterval = 25;
        skills.LoadAdvanced("nova", "base", false);
        Assert.Equal(1, skills.OverrideProvider!.SkillCount);
        Assert.Equal(400, skills.SkillTimeoutMs);
        skills.LoadAdvanced("Nova", false, ClassUseMode.Farm);
        Assert.Equal(2, skills.OverrideProvider.SkillCount);
        Assert.Equal(171, skills.SkillTimeoutMs);
        Assert.True(skills.OverrideProvider.ResetOnTarget);
        Assert.Equal(SkillUseMode.WaitForCooldown, skills.SkillUseMode);
        skills.LoadAdvanced("nova", "solo", false);
        var selected = skills.OverrideProvider!;
        Assert.True(selected.ResetOnTarget);
        Assert.Equal(SkillUseMode.WaitForCooldown, skills.SkillUseMode);
        Assert.Equal((0, 3), selected.GetNextSkill());
        Assert.Null(selected.ShouldUseSkill(0, false));
        Assert.Equal((1, 2), selected.GetNextSkill());
        skills.LoadAdvanced("Nova", "invalid");
        Assert.Equal(5, skills.OverrideProvider.SkillCount);
        Assert.Equal(SkillUseMode.UseIfAvailable, skills.SkillUseMode);
        Assert.Equal(171, skills.SkillTimeoutMs);
        skills.LoadAdvanced("generic", true);
        Assert.Equal(5, skills.OverrideProvider.SkillCount);
        Assert.Empty(game.Calls);
        skills.LoadAdvanced("Nova", "solo");
        Assert.Equal(2, skills.OverrideProvider.SkillCount);
        Assert.Equal(23, Assert.Single(game.Calls, call => (string?)call["op"] == "equip")["query"]!["itemId"]!.GetValue<int>());
    }

    [Fact]
    public void Manual_skill_calls_send_one_request_each_even_when_the_timer_is_off()
    {
        var fight = new Fight();
        var game = new Offline((key, request) => key switch
        {
            "combat.skillCooldown" => 12.5,
            "skua.globalCooldownRemaining:" => "8",
            _ => fight.Answer(key, request),
        });
        var skills = game.Bot().Skills;
        Assert.True(skills.CanUseSkill(2));
        Assert.Equal(12, skills.SkillCooldownRemaining(2));
        Assert.Equal(8, skills.GlobalCooldownRemaining());
        Assert.True(skills.UseSkill(2));
        Assert.Equal([2], fight.Used);
        Assert.Equal(4, game.Calls.Count);
    }

    [Fact]
    public void Skipping_a_step_still_asks_the_provider_before_casting()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var skills = game.Bot().Skills;
        var provider = new Rotation { Decide = step => step switch { 0 => null, 1 => false, _ => true } };
        skills.SetProvider(provider);
        skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 2, Limit));
            Assert.Equal([4, 4], fight.Used.Take(2));
            Assert.Same(provider, skills.OverrideProvider);
            skills.UseBaseProvider();
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Contains(0), Limit));
            Assert.Same(provider, skills.OverrideProvider);
        }
        finally
        {
            skills.Stop();
        }
    }

    [Fact]
    public void Stopping_and_restarting_one_rotation_leaves_the_other_running()
    {
        var left = new Fight();
        var right = new Fight();
        var first = new Offline(left.Answer);
        var a = first.Bot().Skills;
        var b = new Offline(right.Answer).Bot().Skills;
        a.SkillInterval = b.SkillInterval = 20;
        var provider = new Rotation();
        a.SetProvider(provider);
        b.StartAdvanced("1");
        try
        {
            for (var cycle = 1; cycle <= 3; cycle++)
            {
                left.Used.Clear();
                a.Start();
                a.Start();
                Assert.True(SpinWait.SpinUntil(() => !left.Used.IsEmpty, Limit));
                a.Stop();
                Assert.Equal(cycle, provider.Stops);
                var calls = first.Calls.Count;
                var other = right.Used.Count;
                Assert.True(SpinWait.SpinUntil(() => right.Used.Count >= other + 3, Limit));
                Assert.Equal(calls, first.Calls.Count);
                Assert.DoesNotContain(1, left.Used);
                Assert.All(right.Used, skill => Assert.Equal(1, skill));
            }
        }
        finally
        {
            if (a.TimerRunning)
                a.Stop();
            b.Stop();
        }
    }

    [Fact]
    public void Attack_without_target_checks_readiness_with_the_target_override()
    {
        var fight = new Fight { TargetAlive = false };
        var game = new Offline((key, request) => key == "skua.canUseSkill:3" ? request["args"]![1]!.GetValue<bool>() : fight.Answer(key, request));
        var bot = game.Bot();
        bot.Options.AttackWithoutTarget = true;
        bot.Skills.StartAdvanced("3");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            Assert.Equal(3, fight.Used.First());
            Assert.DoesNotContain(game.Calls, call => (string?)call["function"] == "skua.hasTarget");
        }
        finally
        {
            bot.Skills.Stop();
        }
    }

    [Fact]
    public void Global_cooldown_defers_the_provider_and_wakes_before_the_interval()
    {
        var fight = new Fight();
        int checks = 0;
        var game = new Offline((key, request) => key == "skua.skillTurn:false" && Interlocked.Increment(ref checks) == 1
            ? Fight.Turn(cooldown: 20) : fight.Answer(key, request));
        var skills = game.Bot().Skills;
        skills.SkillInterval = 60_000;
        skills.StartAdvanced("1 | 2");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            Assert.Equal(1, fight.Used.First());
            var calls = game.Calls.ToArray();
            var cooldowns = calls.Select((call, index) => (call, index)).Where(entry => (string?)entry.call["function"] == "skua.skillTurn")
                .Select(entry => entry.index).ToArray();
            Assert.Equal(1, cooldowns[1] - cooldowns[0]);
        }
        finally
        {
            skills.Stop();
        }
    }

    [Fact]
    public void A_wait_for_cooldown_times_out_and_moves_to_the_next_step()
    {
        var fight = new Fight();
        fight.Unusable[2] = true;
        var game = new Offline((key, request) => key == "combat.skillCooldown" ? 5000 : fight.Answer(key, request));
        var skills = game.Bot().Skills;
        skills.SkillInterval = 25;
        skills.StartAdvanced("2 | 3", 2, SkillUseMode.WaitForCooldown);
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            Assert.Equal(3, fight.Used.First());
            Assert.Contains(game.Calls, call => (string?)call["op"] == "skillCooldown");
        }
        finally
        {
            skills.Stop();
        }
    }

    [Theory]
    [InlineData(false, SkillUseMode.UseIfAvailable)]
    [InlineData(true, SkillUseMode.UseIfAvailable)]
    [InlineData(true, SkillUseMode.WaitForCooldown)]
    public void A_target_change_restarts_at_the_first_step_without_an_extra_interval(bool unavailable, SkillUseMode mode)
    {
        var fight = new Fight();
        bool changed = false;
        int cooldownChecks = 0;
        var game = new Offline((key, request) =>
        {
            if (changed && key == "skua.getTargetMonster:")
                return """{"MonMapID":2,"MonID":2}""";
            if (!changed && unavailable && key == "combat.canUseSkill")
            {
                changed = true;
                return false;
            }
            if (key == "combat.useSkill")
                changed = true;
            if (!unavailable && key == "skua.globalCooldownRemaining:" && ++cooldownChecks == 1)
                return 10;
            return fight.Answer(key, request);
        });
        var skills = game.Bot().Skills;
        skills.LoadAdvanced("1 | 2", -1, mode);
        skills.OverrideProvider!.ResetOnTarget = true;
        skills.SkillInterval = 60_000;
        skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count == (unavailable ? 1 : 2), Limit));
            Assert.Equal(unavailable ? [1] : new[] { 1, 1 }, fight.Used);
        }
        finally
        {
            skills.Stop();
        }
    }

    [Fact]
    public void Death_and_target_reset_are_delivered_before_a_provider_step()
    {
        var fight = new Fight();
        var provider = new Rotation();
        var game = new Offline((key, request) => key == "player.state" && provider.Deaths == 0 ? "dead" : fight.Answer(key, request));
        var skills = game.Bot().Skills;
        provider.ResetOnTarget = true;
        skills.SetProvider(provider);
        skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => provider.Resets == 2, Limit));
            Assert.Equal(1, provider.Deaths);
            Assert.False(SpinWait.SpinUntil(() => provider.Resets > 2, 30));
            Assert.Empty(fight.Used);
            provider.ResetOnTarget = false;
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
        }
        finally
        {
            skills.Stop();
        }
    }

    [Fact]
    public void A_manual_attack_stop_expires_at_its_limit_without_polling()
    {
        var fight = new Fight();
        var clock = Stopwatch.StartNew();
        TimeSpan? firstCall = null;
        var game = new Offline((key, request) =>
        {
            firstCall ??= clock.Elapsed;
            return fight.Answer(key, request);
        });
        var bot = game.Bot();
        var skills = (Bot.Members.Skills)bot.Skills;
        Assert.Equal(10_000, skills.StopFallbackMs);
        skills.StopFallbackMs = 300;
        bot.UltraBossHelper.SetAttacksStopped(true);
        clock.Restart();
        bot.Skills.StartAdvanced("2");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            Assert.True(firstCall >= TimeSpan.FromMilliseconds(skills.StopFallbackMs), $"called the game after {firstCall}");
            Assert.False(bot.Combat.StopAttacking);
        }
        finally
        {
            skills.Stop();
        }
    }

    [Fact]
    public void The_skill_timer_makes_no_calls_until_the_last_counter_fades()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var bot = game.Bot();
        bot.Combat.EnableCounterHandler = true;
        var version = (int)Assert.Single(game.Calls)["version"]!;
        bot.EventSource.Counters.Deliver(version, faded: false);
        game.Calls.Clear();
        bot.Skills.SkillInterval = 20;
        bot.Skills.StartAdvanced("2");
        try
        {
            Assert.False(SpinWait.SpinUntil(() => !game.Calls.IsEmpty, 100));
            bot.EventSource.Counters.Deliver(version, faded: true);
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
        }
        finally
        {
            bot.Skills.Stop();
        }
    }

    [Fact]
    public void Counterattack_release_only_applies_while_the_timer_is_listening()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var bot = game.Bot();
        var messenger = StrongReferenceMessenger.Default;
        const int channel = (int)MessageChannels.GameEvents;
        bot.Combat.StopAttacking = true;
        bot.Skills.SkillInterval = 20;
        for (int cycle = 0; cycle < 2; cycle++)
        {
            var before = game.Calls.Count;
            bot.Skills.StartAdvanced("2");
            try
            {
                messenger.Send(new CounterAttackMessage(false), channel);
                Assert.False(SpinWait.SpinUntil(() => game.Calls.Count > before, 60));
                messenger.Send(new CounterAttackMessage(true), channel);
                Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
                Assert.False(bot.Combat.StopAttacking);
            }
            finally
            {
                bot.Skills.Stop();
            }
            fight.Used.Clear();
            bot.Combat.StopAttacking = true;
            messenger.Send(new CounterAttackMessage(true), channel);
            Assert.True(bot.Combat.StopAttacking);
            Assert.False(messenger.IsRegistered<CounterAttackMessage, int>(bot.Skills, channel));
        }
    }

    [Theory]
    [InlineData("2 | 3", SkillUseMode.WaitForCooldown)]
    [InlineData("2 WW40 | 3", SkillUseMode.UseIfAvailable)]
    [InlineData("2 WW40 WW1 | 3", SkillUseMode.UseIfAvailable)]
    public void Pausing_during_a_wait_keeps_the_selected_skill(string rotation, SkillUseMode mode)
    {
        var fight = new Fight();
        bool cooldown = mode == SkillUseMode.WaitForCooldown;
        if (cooldown)
            fight.Unusable[2] = true;
        using var paused = new ManualResetEventSlim();
        bool selected = false;
        IScriptSkill? skills = null;
        var game = new Offline((key, request) =>
        {
            if (key == "combat.canUseSkill")
                selected = true;
            if (!paused.IsSet && selected && key == (cooldown ? "combat.skillCooldown" : "player.state"))
            {
                skills!.Pause();
                paused.Set();
                if (cooldown)
                    return 40;
            }
            return fight.Answer(key, request);
        });
        skills = game.Bot().Skills;
        skills.SkillInterval = 20;
        skills.StartAdvanced(rotation, -1, mode);
        try
        {
            Assert.True(paused.Wait(Limit, TestContext.Current.CancellationToken));
            int calls = game.Calls.Count;
            bool polled = SpinWait.SpinUntil(() => game.Calls.Count > calls, 150);
            fight.Unusable.Clear();
            skills.Resume();
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 2, Limit));
            Assert.Equal([2, 3], fight.Used.Take(2));
            Assert.False(polled);
        }
        finally
        {
            skills.Stop();
        }
    }

    [Fact]
    public void A_failing_provider_warns_once_until_a_turn_succeeds()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var skills = game.Bot().Skills;
        int attempts = 0;
        skills.SetProvider(new Rotation
        {
            Decide = _ => Interlocked.Increment(ref attempts) == 4 ? true : throw new InvalidOperationException("Bad rotation"),
        });
        skills.SkillInterval = 10;
        skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => Volatile.Read(ref attempts) >= 7, Limit));
        }
        finally
        {
            skills.Stop();
        }

        Assert.Single(fight.Used);
        Assert.Equal(2, game.Logs.Count);
        Assert.All(game.Logs, message =>
        {
            Assert.Equal("warn", message.Level);
            Assert.Contains(nameof(InvalidOperationException), message.Text);
            Assert.Contains("Bad rotation", message.Text);
        });
    }

    [Fact]
    public void A_paused_timer_resumes_and_can_be_stopped_while_paused()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var skills = game.Bot().Skills;
        skills.SkillInterval = 20;
        skills.StartAdvanced("3");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            skills.Pause();
            Assert.True(skills.TimerRunning);
            Thread.Sleep(50);
            int calls = game.Calls.Count;
            Assert.False(SpinWait.SpinUntil(() => game.Calls.Count > calls, 60));
            skills.Resume();
            Assert.True(SpinWait.SpinUntil(() => game.Calls.Count > calls, Limit));
            skills.Pause();
        }
        finally
        {
            skills.Stop();
        }
        Assert.False(skills.TimerRunning);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void A_waiting_provider_receives_one_stop_before_the_timer_exits(bool shutdown)
    {
        var fight = new Fight();
        var bot = new Offline(fight.Answer).Bot();
        using var deciding = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        var provider = new Rotation
        {
            Decide = _ =>
            {
                deciding.Set();
                return release.Wait(Limit);
            },
            OnStop = () =>
            {
                bot.Skills.Stop();
                release.Set();
            },
        };
        bot.Skills.SetProvider(provider);
        bot.Skills.Start();
        try
        {
            Assert.True(deciding.Wait(Limit, TestContext.Current.CancellationToken));
            bot.Skills.Pause();
            var elapsed = System.Diagnostics.Stopwatch.StartNew();
            if (shutdown)
                bot.Stop();
            else
                bot.Skills.Stop();
            Assert.True(release.Wait(500, TestContext.Current.CancellationToken));
            Assert.True(elapsed.ElapsedMilliseconds < 1000);
            Assert.True(SpinWait.SpinUntil(() => !bot.Skills.TimerRunning, Limit));
            bot.Skills.Stop();
            Assert.Equal(1, provider.Stops);
            Assert.Empty(fight.Used);
        }
        finally
        {
            release.Set();
            bot.Skills.Stop();
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void A_stuck_provider_cannot_change_or_stop_its_replacement(bool stuckInStop)
    {
        var fight = new Fight();
        var skills = new Offline(fight.Answer).Bot().Skills;
        using var deciding = new ManualResetEventSlim();
        using var notified = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        using var finished = new ManualResetEventSlim();
        Thread? oldWorker = null;
        void LateCalls()
        {
            if (!release.Wait(Limit))
                return;
            skills.StartAdvanced("4", 3, SkillUseMode.WaitForCooldown);
            skills.Pause();
            skills.Stop();
            try
            {
                skills.UseSkill(4);
            }
            catch (OperationCanceledException)
            {
                finished.Set();
            }
        }

        var provider = new Rotation
        {
            Decide = _ =>
            {
                oldWorker = Thread.CurrentThread;
                deciding.Set();
                if (stuckInStop)
                    notified.Wait(Limit);
                else
                    LateCalls();
                return true;
            },
            OnStop = () =>
            {
                notified.Set();
                if (stuckInStop)
                    LateCalls();
            },
        };
        skills.SetProvider(provider);
        skills.Start();
        try
        {
            Assert.True(deciding.Wait(Limit, TestContext.Current.CancellationToken));
            var elapsed = System.Diagnostics.Stopwatch.StartNew();
            skills.Stop();
            Assert.InRange(elapsed.ElapsedMilliseconds, 200, 1000);
            Assert.False(skills.TimerRunning);
            Assert.Equal(1, provider.Stops);
            skills.StartAdvanced("1");
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            skills.LoadAdvanced("3");
            var next = skills.OverrideProvider;
            release.Set();
            Assert.True(oldWorker!.Join(Limit));
            Assert.True(finished.Wait(Limit, TestContext.Current.CancellationToken));
            Assert.True(skills.TimerRunning);
            Assert.Same(next, skills.OverrideProvider);
            Assert.Equal(-1, skills.SkillTimeout);
            Assert.Equal(SkillUseMode.UseIfAvailable, skills.SkillUseMode);
            var before = fight.Used.Count;
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count > before, Limit));
            Assert.All(fight.Used, skill => Assert.Equal(1, skill));
        }
        finally
        {
            release.Set();
            skills.Stop();
        }
    }

    [Fact]
    public async Task Retired_provider_continuations_cannot_change_the_next_rotation()
    {
        var fight = new Fight();
        var skills = new Offline(fight.Answer).Bot().Skills;
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var deciding = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        Task? decision = null;
        Task? cleanup = null;
        async Task ChangeProvider()
        {
            await release.Task;
            skills.SetProvider(new Rotation());
            skills.OverrideProvider = null;
            skills.SkillInterval = 60_000;
            skills.SkillTimeoutMs = 20;
            skills.UseBaseProvider();
            skills.Stop();
        }

        skills.SetProvider(new Rotation
        {
            Decide = _ =>
            {
                decision ??= ChangeProvider();
                deciding.TrySetResult();
                return false;
            },
            OnStop = () => cleanup = ChangeProvider(),
        });
        skills.Start();
        try
        {
            await deciding.Task.WaitAsync(Limit, TestContext.Current.CancellationToken);
            skills.Stop();
            skills.SkillInterval = 20;
            skills.StartAdvanced("1");
            var replacement = skills.OverrideProvider;
            release.SetResult();
            await Task.WhenAll(decision!, cleanup!).WaitAsync(Limit, TestContext.Current.CancellationToken);
            Assert.True(skills.TimerRunning);
            Assert.Same(replacement, skills.OverrideProvider);
            Assert.Equal(20, skills.SkillInterval);
            Assert.Equal(-1, skills.SkillTimeoutMs);
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 2, Limit));
            Assert.All(fight.Used, skill => Assert.Equal(1, skill));
        }
        finally
        {
            release.TrySetResult();
            skills.Stop();
        }
    }

    [Theory]
    [InlineData(130)]
    [InlineData(300)]
    public void Stopping_a_rotation_waits_for_both_combat_replies(int latency)
    {
        var fight = new Fight();
        var replies = new ConcurrentQueue<string>();
        var game = new Offline((key, request, cancel) =>
        {
            if (key is "combat.cancelAutoAttack" or "combat.cancelTarget")
            {
                if (cancel.WaitHandle.WaitOne(latency))
                    throw new OperationCanceledException(cancel);
                replies.Enqueue(key);
            }
            return fight.Answer(key, request);
        });
        var skills = game.Bot().Skills;
        skills.SkillInterval = 60_000;
        skills.StartAdvanced("1 | 2");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
        }
        finally
        {
            skills.Stop();
        }
        Assert.False(skills.TimerRunning);
        Assert.Equal(["combat.cancelAutoAttack", "combat.cancelTarget"], replies);
        Assert.Equal((0, 1), skills.OverrideProvider!.GetNextSkill());
    }

    [Fact]
    public void A_late_combat_reply_cannot_cancel_the_new_target_or_rewind_a_restarted_rotation()
    {
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        Thread? cleanup = null;
        var other = new Offline((key, _) =>
        {
            if (key == "combat.cancelAutoAttack")
            {
                cleanup = Thread.CurrentThread;
                entered.Set();
                release.Wait(Limit);
            }
            return null;
        });
        var combat = other.Bot().Combat;
        var fight = new Fight();
        var bot = new Offline(fight.Answer).Bot();
        var rotation = new AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, combat, bot.Flash);
        rotation.Load("1 | 2 | 3");
        bot.Skills.SetProvider(rotation);
        bot.Skills.SkillInterval = 60_000;
        bot.Skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            bot.Skills.Stop();
            Assert.False(bot.Skills.TimerRunning);
            Assert.True(entered.IsSet);
            bot.Skills.Start();
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count == 2, Limit));
            release.Set();
            Assert.True(cleanup!.Join(Limit));
            Assert.Single(other.Calls);
            Assert.Equal([1, 2], fight.Used);
            Assert.Equal((2, 3), rotation.GetNextSkill());
        }
        finally
        {
            release.Set();
            bot.Skills.Stop();
        }
    }

    [Fact]
    public void Cancelling_the_calling_wait_does_not_interrupt_rotation_cleanup()
    {
        using var stop = new CancellationTokenSource();
        var fight = new Fight();
        var game = new Offline((key, request) =>
        {
            if (key == "combat.cancelAutoAttack")
                stop.Cancel();
            return fight.Answer(key, request);
        });
        var bot = game.Bot();
        bot.Skills.SkillInterval = 60_000;
        bot.Skills.StartAdvanced("1 | 2");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            Assert.True(bot.Wait.ForTrue(() => !bot.Skills.TimerRunning, bot.Skills.Stop, 0, stop.Token));
            Assert.False(bot.Skills.TimerRunning);
            Assert.Contains(game.Calls, call => (string?)call["op"] == "cancelTarget");
            Assert.Equal((0, 1), bot.Skills.OverrideProvider!.GetNextSkill());
        }
        finally
        {
            bot.Skills.Stop();
        }
    }

    [Fact]
    public void Script_cancellation_can_interrupt_timer_cleanup()
    {
        var fight = new Fight();
        MiraBot? bot = null;
        var game = new Offline((key, request, cancel) =>
        {
            if (key == "combat.cancelAutoAttack")
            {
                bot!.Stop();
                Assert.True(cancel.IsCancellationRequested);
            }
            return fight.Answer(key, request);
        });
        bot = game.Bot();
        bot.Skills.StartAdvanced("1");
        bot.Skills.Stop();
        Assert.True(bot.ShouldExit);
        Assert.False(bot.Skills.TimerRunning);
        Assert.DoesNotContain(game.Calls, call => (string?)call["op"] == "cancelTarget");
    }

    private sealed class InheritedRotation(MiraBot bot)
        : AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, bot.Combat, bot.Flash);

    private sealed class CustomRotation(MiraBot bot)
        : AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, bot.Combat, bot.Flash), ISkillProvider
    {
        bool? ISkillProvider.ShouldUseSkill(int step, bool ready) => step == 1;
    }

    [Fact]
    public void A_derived_provider_can_replace_the_rotation_decision()
    {
        var fight = new Fight();
        var bot = new Offline(fight.Answer).Bot();
        var provider = new CustomRotation(bot);
        provider.Load("1 | 2");
        bot.Skills.SetProvider(provider);
        bot.Skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => !fight.Used.IsEmpty, Limit));
            Assert.All(fight.Used, skill => Assert.Equal(2, skill));
        }
        finally
        {
            bot.Skills.Stop();
        }
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public void Stopping_the_timer_or_script_interrupts_a_rotation_wait(bool shutdown, bool inherited)
    {
        var fight = new Fight();
        using var waiting = new ManualResetEventSlim();
        Thread? checkingSkill = null;
        var game = new Offline((key, request) =>
        {
            if (key == "combat.canUseSkill")
                checkingSkill = Thread.CurrentThread;
            if (checkingSkill is not null && key == "player.state")
                waiting.Set();
            return fight.Answer(key, request);
        });
        var bot = game.Bot();
        if (inherited)
        {
            var provider = new InheritedRotation(bot);
            provider.Load("1 WW900 | 2");
            bot.Skills.SetProvider(provider);
            bot.Skills.Start();
        }
        else
            bot.Skills.StartAdvanced("1 WW900 | 2");
        try
        {
            Assert.True(waiting.Wait(Limit, TestContext.Current.CancellationToken));
            Thread.Sleep(60);
            var elapsed = System.Diagnostics.Stopwatch.StartNew();
            if (shutdown)
                bot.Stop();
            else
                bot.Skills.Stop();
            Assert.True(SpinWait.SpinUntil(() => !bot.Skills.TimerRunning, Limit));
            Assert.True(checkingSkill!.Join(500));
            Assert.Empty(game.Logs);
            Assert.True(elapsed.ElapsedMilliseconds < 500);
            Assert.Empty(fight.Used);
            Assert.Equal(shutdown, bot.ShouldExit);
        }
        finally
        {
            if (bot.Skills.TimerRunning)
                bot.Skills.Stop();
        }
    }

    [Fact]
    public void Stopping_skills_cancels_the_pending_request_without_stopping_the_script()
    {
        using var run = new CancellationTokenSource();
        var connection = new PendingRead();
        var game = new Game(connection, run.Token);
        var bot = new MiraBot(game, new Status("Test.cs", "Test.dll", run), new ScriptOptions([]), new Dialogs(game));
        bot.Skills.SetProvider(new Rotation());
        bot.Skills.Start();
        try
        {
            Assert.True(SpinWait.SpinUntil(() => connection.Started, Limit));
            Assert.True(bot.Player.IsMember);
            bot.Skills.Stop();
            Assert.True(connection.Cancelled);
            Assert.False(connection.Sibling.IsCancellationRequested);
            Assert.False(bot.ShouldExit);
            Assert.True(bot.Player.IsMember);
        }
        finally
        {
            run.Cancel();
        }
    }

    private sealed class PendingRead : IConnection
    {
        public volatile bool Started;
        public bool Cancelled;
        public CancellationToken Sibling;
        public CancellationToken Stopping => CancellationToken.None;

        public byte[]? Call(byte[] request, CancellationToken cancel)
        {
            if (Started)
            {
                Sibling = cancel;
                return "true"u8.ToArray();
            }
            Started = true;
            Cancelled = cancel.WaitHandle.WaitOne(Limit);
            cancel.ThrowIfCancellationRequested();
            return null;
        }

        public byte[]? Ask(byte[] dialog, CancellationToken cancel) => throw new NotSupportedException();
        public void Log(string level, string text) { }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Stopping_skills_cancels_the_providers_pending_combat_call(bool farm)
    {
        var pending = farm ? "combat.attack" : "player.waitForCombatExit";
        var fight = new Fight();
        using var started = new ManualResetEventSlim();
        using var cancelled = new ManualResetEventSlim();
        var game = new Offline((key, request, token) =>
        {
            if (key != pending)
                return fight.Answer(key, request);
            started.Set();
            if (token.WaitHandle.WaitOne(Limit))
                cancelled.Set();
            token.ThrowIfCancellationRequested();
            return false;
        });
        var bot = game.Bot();
        bot.Skills.SetProvider(new Rotation
        {
            Decide = _ =>
            {
                if (!farm)
                    return bot.Wait.ForCombatExit(0);
                bot.Hunt.ForItem("Frogzard", "Gem", 1);
                return true;
            },
        });
        bot.Skills.Start();
        try
        {
            Assert.True(started.Wait(Limit, TestContext.Current.CancellationToken));
            bot.Skills.Stop();
            Assert.True(cancelled.IsSet);
            Assert.DoesNotContain(game.Calls, c => (string?)c["op"] is "cancelAutoAttack" or "cancelTarget");
            Assert.True(bot.Player.Playing);
            Assert.Empty(fight.Used);
        }
        finally
        {
            bot.Stop();
        }
    }

    [Fact]
    public void Cancelling_a_run_interrupts_an_unlimited_cooldown_wait()
    {
        var fight = new Fight();
        fight.Unusable[1] = true;
        var game = new Offline((key, request) => key == "combat.skillCooldown" ? 60_000 : fight.Answer(key, request));
        var bot = game.Bot();
        bot.Skills.SkillInterval = 60_000;
        bot.Skills.StartAdvanced("1 | 2", 0, SkillUseMode.WaitForCooldown);
        try
        {
            Assert.True(SpinWait.SpinUntil(() => game.Calls.Any(call => (string?)call["op"] == "skillCooldown"), Limit));
            bot.Stop();
            Assert.True(SpinWait.SpinUntil(() => !bot.Skills.TimerRunning, Limit));
            Assert.Empty(fight.Used);
            Assert.False(StrongReferenceMessenger.Default.IsRegistered<CounterAttackMessage, int>(bot.Skills, (int)MessageChannels.GameEvents));
        }
        finally
        {
            if (bot.Skills.TimerRunning)
                bot.Skills.Stop();
        }
    }

    [Fact]
    public void A_rank_change_unlocks_a_step_without_reading_the_skill_list_every_turn()
    {
        var fight = new Fight();
        int rank = 1;
        var game = new Offline((key, request) => key switch
        {
            "skua.skillTurn:false" => Fight.Turn(rank: rank),
            "flash.getGameObject:world.actions.active" when rank == 1 => """[{},{"isOK":false},{"isOK":true}]""",
            _ => fight.Answer(key, request),
        });
        var skills = game.Bot().Skills;
        skills.SkillInterval = 20;
        skills.StartAdvanced("1 | 2");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 3, Limit));
            Assert.All(fight.Used, skill => Assert.Equal(2, skill));
            Volatile.Write(ref rank, 2);
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Contains(1), Limit));
            Assert.Equal(2, game.Calls.Count(call => (string?)call["function"] == "flash.getGameObject"
                && (string?)call["args"]![0] == "world.actions.active"));
        }
        finally
        {
            skills.Stop();
        }
    }

    private sealed class Rotation : ISkillProvider
    {
        private int next;
        public int SkillCount => 3;
        public bool ResetOnTarget { get; set; }
        public int Stops;
        public int Deaths;
        public int Resets;
        public Func<int, bool?> Decide { get; init; } = _ => true;
        public Action? OnStop { get; init; }

        public (int, int) GetNextSkill()
        {
            var step = next++ % SkillCount;
            return (step, step + 2);
        }

        public bool? ShouldUseSkill(int skillIndex, bool canUse) => Decide(skillIndex);

        public bool OnTargetReset()
        {
            if (!ResetOnTarget)
                return false;
            Interlocked.Increment(ref Resets);
            return true;
        }

        public void OnPlayerDeath() => Interlocked.Increment(ref Deaths);

        public void Stop()
        {
            Interlocked.Increment(ref Stops);
            OnStop?.Invoke();
        }

        public void Load(string file) => throw new NotSupportedException();
        public void Save(string file) => throw new NotSupportedException();
    }
}
