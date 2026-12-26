using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

public class RunnerTests
{
    [ModuleInitializer]
    internal static void ContainFaults() => RunContext.ContainFaults();

    [Theory]
    [InlineData("void SkuaVersionChecker(string version)", "SkuaVersionChecker(\"1.3\")")]
    [InlineData("async Task SkuaVersionCheckerAsync()", "SkuaVersionCheckerAsync().GetAwaiter().GetResult()")]
    public void CoreBots_can_read_the_version_without_running_its_update_check(string checker, string call)
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "CoreBots.cs"), $$"""
                public class CoreBots
                {
                    public void SetOptions(IScriptInterface bot)
                    {
                        {{call}};
                        bot.Log(bot.Version.ToString());
                    }

                    private {{checker}} => throw new InvalidOperationException("Outdated Skua");
                    private void AprilFools() { }
                    private void UserSpecificMessages() { }
                    private void CollectData() { }
                    private void AutoReport() { }
                }
                """);
            File.WriteAllText(Path.Combine(scripts, "Daily.cs"), """
                //cs_include Scripts/CoreBots.cs
                public class Daily
                {
                    public void ScriptMain(IScriptInterface bot) => new CoreBots().SetOptions(bot);
                }
                """);

            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Daily.cs");

            var game = new Offline();
            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), compiled["core"]!.ToString(), compiled["class"]!.ToString(), "Daily.cs", "{}"u8.ToArray()), game);

            Assert.Equal("completed", outcome.Kind);
            Assert.Contains(("info", "0.0.0.0"), game.Logs);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_script_starts_after_its_game_events_are_subscribed()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Joiner.cs"),
                """public class Joiner { public void ScriptMain(IScriptInterface bot) => bot.Map.Join("battleon"); }""");
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Joiner.cs");
            var order = new ConcurrentQueue<string>();
            var game = new Offline((key, _) =>
            {
                switch (key)
                {
                    case "skua.events":
                        Thread.Sleep(300);
                        order.Enqueue("subscribed");
                        break;
                    case "player.joinMap":
                        order.Enqueue("joined");
                        break;
                }
                return null;
            });

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Joiner.cs", "{}"u8.ToArray()), game);

            Assert.Equal("completed", outcome.Kind);
            Assert.Equal(["subscribed", "joined"], order);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Stopping_boosts_restores_the_players_switch_while_the_script_keeps_running(bool enabled)
    {
        var registry = new Registry();
        registry.BoostConfig["enabled"] = enabled;
        var boosts = (Bot.Members.Boosts)new Offline(registry.Answer).Bot().Boosts;
        boosts.UseGoldBoost = true;
        boosts.GoldBoostID = 901;
        boosts.Start();
        Assert.True((bool)registry.BoostConfig["enabled"]!);
        boosts.Stop();
        Assert.Equal(enabled, (bool)registry.BoostConfig["enabled"]!);
        Assert.DoesNotContain(registry.Boosts, boost => boost is JsonObject item && (int)item["itemId"]! == 901);

        registry.BoostConfig["enabled"] = !enabled;
        registry.Boosts.Add(new JsonObject { ["itemId"] = 901 });
        boosts.Start();
        await boosts.StopAsync();
        Assert.Equal(!enabled, (bool)registry.BoostConfig["enabled"]!);
        Assert.Contains(registry.Boosts, boost => boost is JsonObject item && (int)item["itemId"]! == 901);
        registry.BoostConfig["enabled"] = enabled;
        boosts.Restore(TestContext.Current.CancellationToken);
        Assert.Equal(enabled, (bool)registry.BoostConfig["enabled"]!);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Resetting_options_applies_defaults_until_the_run_restores_the_players_settings(bool toDefault)
    {
        var registry = new Registry();
        var bot = new Offline(registry.Answer).Bot();
        var options = (Bot.Members.Options)bot.Options;
        options.InfiniteRange = true;
        options.CustomName = "Farmer";
        options.AcceptAllDrops = true;
        options.AcceptACDrops = true;
        options.RejectAllDrops = true;
        bot.Drops.Stop();
        options.AutoRelogin = true;
        options.ActionDelay = 75;
        if (toDefault)
            options.ResetToDefault();
        else
            options.Reset();

        Assert.False(options.InfiniteRange);
        Assert.Equal(800, options.ActionDelay);
        Assert.False((bool)registry.Settings["infiniteRange"]!);
        Assert.Null(registry.Settings["customName"]);
        Assert.False((bool)registry.DropConfig["acceptAc"]!);
        Assert.False((bool)registry.DropConfig["acceptNonAc"]!);
        Assert.False((bool)registry.DropConfig["rejectOthers"]!);
        Assert.False((bool)registry.DropConfig["enabled"]!);
        Assert.False((bool)registry.Relogin["enabled"]!);

        options.Restore(TestContext.Current.CancellationToken);
        Assert.Equal("Hero", (string?)registry.Settings["customName"]);
    }

    [Fact]
    public void A_run_takes_back_the_drops_quests_and_settings_it_changed_and_leaves_the_players_own()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Farmer.cs"), """
                public class Farmer
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Drops.Clear();
                        bot.Drops.Add("Gold Voucher 100k", " player pick ");
                        bot.Drops.Add(5150);
                        bot.Drops.Clear();
                        bot.Drops.Add("Gold Voucher 100k");
                        bot.Drops.Remove("Player Pick", "Never Added");
                        bot.Drops.RejectElse = true;
                        bot.Drops.Start();
                        bot.Options.AcceptAllDrops = true;
                        bot.Quests.RegisterQuests(4242, 1);
                        bot.Options.InfiniteRange = true;
                        bot.Options.CustomName = "Skua user";
                        bot.Options.InfiniteRange = false;
                        bot.Options.InfiniteRange = true;
                        bot.Options.AutoRelogin = true;
                        bot.Options.LagKiller = true;
                        bot.Boosts.UseGoldBoost = true;
                        bot.Boosts.GoldBoostID = 900;
                        bot.Boosts.UseClassBoost = true;
                        bot.Boosts.ClassBoostID = 901;
                        bot.Boosts.Start();
                        bot.Boosts.Stop();
                        bot.Boosts.Start();
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Farmer.cs");
            var registry = new Registry();
            var game = new Offline((key, request) => registry.Answer(key, request));

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Farmer.cs", "{}"u8.ToArray()), game);

            Assert.Equal("completed", outcome.Kind);
            Assert.Equal(["Player Pick"], registry.Drops.Select(drop => drop.ToJsonString().Trim('"')));
            Assert.DoesNotContain(game.Calls, call => (string?)call["domain"] == "dropRegistry" && (string?)call["op"] == "unregister" && (call["items"]!.ToJsonString().Contains("Player Pick", StringComparison.OrdinalIgnoreCase) || call["items"]!.ToJsonString().Contains("Never Added")));
            Assert.Contains(game.Calls, call => (string?)call["domain"] == "dropRegistry" && (bool?)call["acceptNonAc"] == true);
            Assert.Equal("""{"enabled":false,"acceptAc":false,"acceptAcMemberOnly":false,"acceptNonAc":false,"acceptNonAcMemberOnly":false,"rejectOthers":false}""", registry.DropConfig.ToJsonString());
            Assert.Equal([(1, 77)], registry.Quests);
            Assert.Equal(["\"Gold Boost! (20 min)\"", """{"itemId":900}"""], registry.Boosts.Select(boost => boost.ToJsonString()));
            Assert.DoesNotContain(game.Calls, call => (string?)call["domain"] == "boostRegistry" && (string?)call["op"] == "unregister" && call["items"]!.ToJsonString().Contains("900"));
            Assert.Contains(game.Calls, call => (string?)call["domain"] == "boostRegistry" && (bool?)call["enabled"] == true);
            Assert.Equal("""{"enabled":false}""", registry.BoostConfig.ToJsonString());
            Assert.Equal("""{"enabled":false}""", registry.QuestConfig.ToJsonString());
            Assert.Equal("""{"infiniteRange":false,"customName":"Hero","rendering":"minimal"}""", registry.Settings.ToJsonString());
            Assert.DoesNotContain(game.Calls, call => (string?)call["op"] == "update" && call.ContainsKey("rendering"));
            Assert.Equal("""{"enabled":false,"server":null}""", registry.Relogin.ToJsonString());
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_run_warns_when_mira_drops_game_events_it_could_not_deliver_in_time()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Joiner.cs"),
                """public class Joiner { public void ScriptMain(IScriptInterface bot) => bot.Map.Join("battleon"); }""");
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Joiner.cs");
            var reads = 0;
            using var caughtUp = new ManualResetEventSlim();
            var game = new Offline((key, _) =>
            {
                switch (key)
                {
                    case "feeds.next" when Interlocked.Increment(ref reads) == 1:
                        return new JsonObject { ["lagged"] = true, ["items"] = new JsonArray() };
                    case "feeds.next":
                        caughtUp.Set();
                        break;
                    case "player.joinMap":
                        caughtUp.Wait(TimeSpan.FromSeconds(5));
                        break;
                }
                return null;
            });

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Joiner.cs", "{}"u8.ToArray()), game);

            Assert.Equal("completed", outcome.Kind);
            Assert.Contains(game.Logs, log => log.Level == "warn" && log.Text.Contains("fell behind"));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_stop_callback_that_writes_late_cannot_undo_the_restore()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Stopper.cs"), """
                public class Stopper
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Options.CustomName = "Skua user";
                        bot.Events.ScriptStopping += _ =>
                        {
                            Task.Run(() =>
                            {
                                Thread.Sleep(200);
                                bot.Options.CustomName = "Late";
                            });
                            return true;
                        };
                        bot.Stop();
                        bot.Sleep(5000);
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Stopper.cs");
            var registry = new Registry();
            var game = new Offline((key, request) => registry.Answer(key, request));

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Stopper.cs", "{}"u8.ToArray()), game);
            Thread.Sleep(600);

            Assert.Equal("stopped", outcome.Kind);
            Assert.Equal("Hero", (string?)registry.Settings["customName"]);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_stop_handler_that_sleeps_runs_to_the_end()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Stopper.cs"), """
                public class Stopper
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Events.ScriptStopping += _ =>
                        {
                            var slept = System.Diagnostics.Stopwatch.StartNew();
                            bot.Sleep(100);
                            bot.Log($"Slept {slept.ElapsedMilliseconds >= 90}");
                            return true;
                        };
                        bot.Stop();
                        bot.Sleep(5000);
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Stopper.cs");
            var game = new Offline();

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Stopper.cs", "{}"u8.ToArray()), game);

            Assert.Equal("stopped", outcome.Kind);
            Assert.Contains(("info", "Slept True"), game.Logs);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_script_can_wait_for_combat_and_stop_without_blocking_cleanup()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-wait-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Rest.cs"), """
                public class Rest
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Events.ScriptStopping += _ =>
                        {
                            int checks = 0;
                            bool Check() { checks++; return false; }
                            var sync = bot.Wait.ForTrue(Check, 4, 0);
                            var asyncResult = bot.Wait.ForTrueAsync(Check, 4, 0).GetAwaiter().GetResult();
                            bot.Log($"waits {sync} {asyncResult} {checks}");
                            bot.Hunt.Monster("Missing");
                            bot.Kill.ForItem("Missing", "Gem", 1);
                            if (bot.Wait.ForCombatExit(timeout: -1) && bot.Player.IsMember)
                                bot.Log("cleanup");
                            return true;
                        };
                        bot.Wait.WAIT_SLEEP = 20;
                        if (!bot.Wait.ForCombatExit(timeout: 5))
                            bot.Stop();
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Rest.cs");
            var game = new Offline((key, _) =>
                key switch { "player.waitForCombatExit" => false, "player.member" => true, _ => null });
            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Rest.cs", "{}"u8.ToArray()), game);

            Assert.Equal("stopped", outcome.Kind);
            Assert.Equal(["waits True True 2", "cleanup"], game.Logs.Select(log => log.Text));
            Assert.DoesNotContain(game.Calls, call => call["function"]?.ToString() is "skua.getMonsters" or "skua.hasItem");
            var wait = Assert.Single(game.Calls, call => call["op"]?.ToString() == "waitForCombatExit");
            Assert.Single(game.Calls, call => call["op"]?.ToString() == "member");
            Assert.Equal(100, wait["timeoutMs"]?.GetValue<int>());
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_thread_from_the_run_cannot_sleep_while_stop_handlers_run()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Stopper.cs"), """
                public class Stopper
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        var stopping = new TaskCompletionSource();
                        var worker = Task.Run(async () =>
                        {
                            await stopping.Task;
                            try
                            {
                                bot.Sleep(25);
                                bot.Log("Sleep returned");
                            }
                            catch (OperationCanceledException)
                            {
                                bot.Log("Sleep cancelled");
                            }
                            try
                            {
                                await bot.SleepAsync(25);
                                bot.Log("SleepAsync returned");
                            }
                            catch (OperationCanceledException)
                            {
                                bot.Log("SleepAsync cancelled");
                            }
                        });
                        bot.Events.ScriptStopping += _ =>
                        {
                            stopping.SetResult();
                            worker.Wait();
                            return true;
                        };
                        bot.Stop();
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Stopper.cs");
            var game = new Offline();

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Stopper.cs", "{}"u8.ToArray()), game);

            Assert.Equal("stopped", outcome.Kind);
            Assert.Equal(["Sleep cancelled", "SleepAsync cancelled"], game.Logs.Select(log => log.Text));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_sleep_after_the_stop_handlers_end_is_cancelled()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Stopper.cs"), """
                public class Stopper
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Events.ScriptStopping += _ =>
                        {
                            Task.Run(() =>
                            {
                                Thread.Sleep(200);
                                try
                                {
                                    bot.Sleep(5000);
                                    bot.Log("Late sleep returned");
                                }
                                catch (Exception error)
                                {
                                    bot.Log($"Late sleep threw {error.GetType().Name}");
                                }
                            });
                            return true;
                        };
                        bot.Stop();
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Stopper.cs");
            var game = new Offline();

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Stopper.cs", "{}"u8.ToArray()), game);

            Assert.Equal("stopped", outcome.Kind);
            Assert.True(SpinWait.SpinUntil(() => !game.Logs.IsEmpty, 3000));
            Assert.Equal(["Late sleep threw OperationCanceledException"], game.Logs.Select(log => log.Text));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_game_error_while_a_run_stops_its_skills_is_a_warning_not_a_crash()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Fighter.cs"),
                """public class Fighter { public void ScriptMain(IScriptInterface bot) => bot.Skills.Start(); }""");
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Fighter.cs");
            var game = new Offline((key, _) => key is "combat.cancelAutoAttack" or "combat.cancelTarget"
                ? throw new MiraException("TypeError: Error #1009: Cannot access a property or method of a null object reference.")
                : null);

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Fighter.cs", "{}"u8.ToArray()), game);

            Assert.Equal("completed", outcome.Kind);
            Assert.Contains(game.Logs, log => log.Level == "warn" && log.Text.Contains("Error #1009"));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_fault_on_a_thread_the_runner_does_not_guard_fails_only_its_own_run()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Crasher.cs"), """
                public class Crasher
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        ThreadPool.QueueUserWorkItem(_ => throw new InvalidOperationException("The crasher broke."));
                        bot.Sleep(5000);
                    }
                }
                """);
            File.WriteAllText(Path.Combine(scripts, "Waiter.cs"),
                """public class Waiter { public void ScriptMain(IScriptInterface bot) => bot.Map.Join("battleon"); }""");
            var crasher = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Crasher.cs");
            var waiter = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Waiter.cs");
            using var joining = new ManualResetEventSlim();
            using var crasherEnded = new ManualResetEventSlim();
            var waiterGame = new Offline((key, _) =>
            {
                switch (key)
                {
                    case "player.joinMap":
                        joining.Set();
                        Assert.True(crasherEnded.Wait(TimeSpan.FromSeconds(10)));
                        break;
                }
                return null;
            });
            Outcome? waited = null;
            var waiting = new Thread(() => waited = Run(
                new Start(2, waiter["assembly"]!.ToString(), null, waiter["class"]!.ToString(), "Waiter.cs", "{}"u8.ToArray()), waiterGame));
            waiting.Start();
            Assert.True(joining.Wait(TimeSpan.FromSeconds(10)));

            var crashed = Run(
                new Start(1, crasher["assembly"]!.ToString(), null, crasher["class"]!.ToString(), "Crasher.cs", "{}"u8.ToArray()), new Offline());
            crasherEnded.Set();
            waiting.Join();

            Assert.Equal("failed", crashed.Kind);
            Assert.Equal("The crasher broke.", crashed.Message);
            Assert.Equal("completed", waited?.Kind);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_finished_run_preserves_System_Text_Json_and_Newtonsoft_Json_output_and_releases_its_scripts()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-run-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            var skills = Path.Combine(root.FullName, "AdvancedSkills.json");
            File.WriteAllText(skills, """{"ArchMage":{"Base":{"skillUseMode":"WaitForCooldown","skills":[{"skillId":1}]}}}""");
            File.WriteAllText(Path.Combine(scripts, "Prober.cs"), $$"""
                using System.ComponentModel;
                using System.ComponentModel.DataAnnotations;
                using System.Data;
                using System.Net.Http.Json;
                using System.Text.Json;
                using Stj = System.Text.Json.Serialization;

                public class Prober
                {
                    public Prober()
                    {
                        CheckType(typeof(DataTable), "system.data");
                        var settings = new JsonSerializerSettings { TypeNameHandling = TypeNameHandling.All };
                        var current = JsonConvert.SerializeObject(new List<DataTable>(), settings);
                        const string legacy = "{\"$type\":\"System.Collections.Generic.List`1[[System.Data.DataTable, System.Data]], mscorlib\",\"$values\":[]}";
                        foreach (var json in new[] { current, legacy })
                        {
                            if (JsonConvert.DeserializeObject<object>(json, settings) is not List<DataTable> ||
                                JsonConvert.DeserializeObject<List<DataTable>>(json, settings)?.Count != 0)
                                throw new InvalidOperationException($"Could not restore the script's generic type from {json}.");
                        }
                    }

                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Map.Join("battleon");
                        if (Mira.Skua.Bot.Json.Node(Mode.Second)?.ToString() != "1")
                            throw new InvalidOperationException("The JSON helper changed the enum value.");
                        using var content = JsonContent.Create(new { ItemId = 7 }, options: new JsonSerializerOptions(JsonSerializerDefaults.Web));
                        bot.Log(content.ReadAsStringAsync().GetAwaiter().GetResult());
                        bot.Log(JsonConvert.SerializeObject(new { Sequence = 42 }));
                        CheckType(typeof(ColorConverter), "system.drawing");
                        CheckType(typeof(TypeConverter), "system");
                        CheckType(typeof(TypeDescriptor), "NETSTANDARD");
                        CheckType(typeof(System.Data.DataRowExtensions), "system.data.datasetextensions");
                        CheckType(typeof(RequiredAttribute), "system.componentmodel.dataannotations");
                        RoundTrip(Color.Red, "Red");
                        RoundTrip(new Point(3, 4), "3, 4");
                        RoundTrip(new Size(5, 6), "5, 6");
                        RoundTrip(new SizeF(2.5f, 7), "2.5, 7");
                        RoundTrip(new Rectangle(1, 2, 3, 4), "1, 2, 3, 4");
                        if (TypeDescriptor.GetConverter(typeof(Component)) is not ComponentConverter)
                            throw new InvalidOperationException("Component lost its converter.");
                        CheckType(typeof(TypeDescriptor), "netstandard");
                        CheckType(typeof(DataTable), "System.Data");
                        CheckType(typeof(System.Data.DataRowExtensions), "System.Data.DataSetExtensions");
                        CheckType(typeof(RequiredAttribute), "System.ComponentModel.DataAnnotations");
                        object rows = new System.Data.DataView();
                        object metadata = new AssociatedMetadataTypeTypeDescriptionProvider(typeof(Drop));
                        if (rows is not IBindingList || metadata is not TypeDescriptionProvider)
                            throw new InvalidOperationException("Data views and annotations must share the script's component model.");
                        IDictionary<string, object> expando = new ExpandoObject();
                        expando["Zone"] = "Yulgar";
                        bot.Flash.CallGameFunction("world.probe",
                            new Drop { Id = 7, Name = "gem", Extra = new() { ["rare"] = true } },
                            new List<Dictionary<DateTime, int[]>> { new() { [new DateTime(2026, 12, 1)] = [1, 2] } },
                            expando,
                            Mode.Second);
                        if (new Mira.Skua.Bot.AdvancedSkills(@"{{skills}}").LoadedSkills.Count != 1)
                            throw new InvalidOperationException("The class rotations didn't load.");
                    }

                    private static void RoundTrip<T>(T expected, string text)
                    {
                        var json = $"\"{text}\"";
                        var value = JsonConvert.DeserializeObject<T>(json);
                        if (!Equals(expected, value) || JsonConvert.SerializeObject(value) != json)
                            throw new InvalidOperationException($"Could not round-trip {json} as {typeof(T)}.");
                    }

                    private static void CheckType(Type type, string assembly)
                    {
                        var name = $"{type.FullName}, {assembly}";
                        if (Type.GetType(name) != type || JsonConvert.DeserializeObject<Type>(JsonConvert.SerializeObject(name)) != type)
                            throw new InvalidOperationException($"Could not resolve {name} to the script's type.");
                    }
                }

                public class Item
                {
                    [Stj.JsonPropertyOrder(-1)]
                    public int Id { get; set; }
                }

                public class Drop : Item
                {
                    [Stj.JsonConverter(typeof(Shout))]
                    public string Name { get; set; } = "";

                    [Stj.JsonIgnore(Condition = Stj.JsonIgnoreCondition.WhenWritingNull)]
                    public string? Note { get; set; }

                    [Stj.JsonExtensionData]
                    public Dictionary<string, object> Extra { get; set; } = [];
                }

                public class Shout : Stj.JsonConverter<string>
                {
                    public override string Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options) => reader.GetString()!;

                    public override void Write(Utf8JsonWriter writer, string value, JsonSerializerOptions options) =>
                        writer.WriteStringValue(value.ToUpperInvariant());
                }

                public enum Mode { First, Second }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Prober.cs");
            Assert.Null(compiled["options"]!["unread"]);
            var start = new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Prober.cs", "{}"u8.ToArray());
            var game = new Offline();

            var first = Run(start, game, out var released);
            for (var i = 0; released.IsAlive && i < 20; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            var second = Run(start with { Run = 2 }, game);

            Assert.Equal(Outcome.Completed, first);
            Assert.False(released.IsAlive);
            Assert.Equal("completed", second.Kind);
            Assert.Equal(2, game.Calls.Count(call => call["op"]?.ToString() == "joinMap"));
            Assert.Equal(2, game.Logs.Count(log => log.Level == "info" && log.Text == """{"itemId":7}"""));
            Assert.Equal(2, game.Logs.Count(log => log.Level == "info" && log.Text == """{"Sequence":42}"""));
            const string probe = """["world.probe",{"id":7,"name":"GEM","rare":true},[{"2026-12-01T00:00:00":[1,2]}],{"Zone":"Yulgar"},1]""";
            Assert.Equal(
                [probe, probe],
                game.Calls.Where(call => call["function"]?.ToString() == "flash.callGameFunction").Select(call => call["args"]!.ToJsonString()));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void A_script_can_edit_a_linked_row_and_leave_the_loop_early(bool rejectWrite)
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-flash-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Labels.cs"), """
                using Skua.Core.Flash;

                public class Labels
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        IFlashUtil flash = bot.Flash;
                        using var rows = (FlashArray<object>)flash.CreateFlashObject<object>("labels").ToArray();
                        FlashObject<object> visited = null;
                        foreach (var row in rows)
                        {
                            visited = row;
                            using var name = row.GetChild<string>("name");
                            name.Value = name.Value.ToUpperInvariant();
                            break;
                        }
                        try
                        {
                            visited.Value = null;
                            throw new Exception("The row was still open.");
                        }
                        catch (InvalidOperationException) { }
                        using var refresh = flash.CreateFlashObject<object>("refresh");
                        flash.Call("lnkCall", refresh.ID);
                        flash.CallGameFunction("notify", 5, true);
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Labels.cs");
            var game = new Offline((key, _) =>
                key switch
                {
                    "flash.setGameObject:labels.0.name" when rejectWrite => throw new MiraException("Read-only label"),
                    "flash.getGameObject:labels.length" => 3,
                    "flash.getGameObject:labels.0.name" => "\"amber\"",
                    _ => null,
                });

            var outcome = Run(
                new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(), "Labels.cs", "{}"u8.ToArray()), game);

            var expected = new List<string>
            {
                """flash.getGameObject:["labels.length"]""",
                """flash.getGameObject:["labels.0.name"]""",
                """flash.setGameObject:["labels.0.name","AMBER"]""",
            };
            if (rejectWrite)
            {
                Assert.Equal("failed", outcome.Kind);
                Assert.Equal("Read-only label", outcome.Message);
            }
            else
            {
                Assert.Equal(Outcome.Completed, outcome);
                expected.Add("""flash.callGameFunction0:["refresh"]""");
                expected.Add("""flash.callGameFunction:["notify",5,true]""");
            }
            Assert.Equal(expected, game.Calls.Where(call => call["function"] is not null)
                .Select(call => $"{call["function"]}:{call["args"]!.ToJsonString()}"));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    private static Outcome Run(Start start, IConnection game) => Run(start, game, out _);

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static Outcome Run(Start start, IConnection game, out WeakReference released)
    {
        var context = new RunContext($"test-run-{start.Run}", start.Core);
        released = new WeakReference(context);
        try
        {
            return context.Runner().Run(start, game);
        }
        finally
        {
            context.Unload();
        }
    }

    private sealed class Registry
    {
        public List<JsonNode> Drops { get; } = ["Player Pick"];
        public JsonObject DropConfig { get; } = new()
        {
            ["enabled"] = false,
            ["acceptAc"] = false,
            ["acceptAcMemberOnly"] = false,
            ["acceptNonAc"] = false,
            ["acceptNonAcMemberOnly"] = false,
            ["rejectOthers"] = false,
        };
        public List<(int Id, int? Reward)> Quests { get; } = [(1, 77)];
        public List<JsonNode> Boosts { get; } = ["Gold Boost! (20 min)", new JsonObject { ["itemId"] = 900 }];
        public JsonObject QuestConfig { get; } = new() { ["enabled"] = false };
        public JsonObject BoostConfig { get; } = new() { ["enabled"] = false };
        public JsonObject Settings { get; } = new() { ["infiniteRange"] = false, ["customName"] = "Hero", ["rendering"] = "minimal" };
        public JsonObject Relogin { get; } = new() { ["enabled"] = false, ["server"] = null };

        public JsonNode? Answer(string key, JsonObject request)
        {
            lock (this)
            {
                switch (key)
                {
                    case "dropRegistry.registered":
                        return new JsonArray(Drops.Select(drop => drop.DeepClone()).ToArray());
                    case "dropRegistry.config":
                        return DropConfig.DeepClone();
                    case "dropRegistry.register":
                        foreach (var item in request["items"]!.AsArray())
                            if (!Drops.Any(drop => Same(drop, item)))
                                Drops.Add(item!.DeepClone());
                        break;
                    case "dropRegistry.unregister":
                        Drops.RemoveAll(drop => request["items"]!.AsArray().Any(item => Same(drop, item)));
                        break;
                    case "dropRegistry.unregisterAll":
                        Drops.Clear();
                        break;
                    case "dropRegistry.configure":
                        Configure(DropConfig, request);
                        return DropConfig.DeepClone();
                    case "questRegistry.registered":
                        return new JsonArray(Quests.Select(quest => (JsonNode)new JsonObject { ["questId"] = quest.Id, ["rewardItemId"] = quest.Reward }).ToArray());
                    case "questRegistry.config":
                        return QuestConfig.DeepClone();
                    case "questRegistry.register":
                        foreach (var quest in request["quests"]!.AsArray())
                        {
                            var id = (int)quest!["questId"]!;
                            var reward = (int?)quest["rewardItemId"];
                            var at = Quests.FindIndex(entry => entry.Id == id);
                            if (at < 0)
                                Quests.Add((id, reward));
                            else
                                Quests[at] = (id, reward);
                        }
                        break;
                    case "questRegistry.unregister":
                        Quests.RemoveAll(entry => request["questIds"]!.AsArray().Any(quest => (int)quest! == entry.Id));
                        break;
                    case "questRegistry.unregisterAll":
                        Quests.Clear();
                        break;
                    case "questRegistry.configure":
                        Configure(QuestConfig, request);
                        return QuestConfig.DeepClone();
                    case "boostRegistry.registered":
                        return new JsonArray(Boosts.Select(boost => boost.DeepClone()).ToArray());
                    case "boostRegistry.register":
                        foreach (var item in request["items"]!.AsArray())
                            if (!Boosts.Any(boost => JsonNode.DeepEquals(boost, item)))
                                Boosts.Add(item!.DeepClone());
                        break;
                    case "boostRegistry.config":
                        return BoostConfig.DeepClone();
                    case "boostRegistry.configure":
                        Configure(BoostConfig, request);
                        return BoostConfig.DeepClone();
                    case "boostRegistry.unregister":
                        Boosts.RemoveAll(boost => request["items"]!.AsArray().Any(item => JsonNode.DeepEquals(boost, item)));
                        break;
                    case "settings.get":
                        return Settings.DeepClone();
                    case "settings.update":
                        Configure(Settings, request);
                        return Settings.DeepClone();
                    case "autoRelogin.get":
                        return Relogin.DeepClone();
                    case "autoRelogin.update":
                        Configure(Relogin, request);
                        return Relogin.DeepClone();
                }
                return null;
            }
        }

        private static bool Same(JsonNode? drop, JsonNode? item) =>
            drop is JsonValue name && item is JsonValue other
                ? string.Equals(name.GetValue<string>().Trim(), other.GetValue<string>().Trim(), StringComparison.OrdinalIgnoreCase)
                : JsonNode.DeepEquals(drop, item);

        private static void Configure(JsonObject config, JsonObject request)
        {
            foreach (var (field, value) in request)
                if (field is not ("domain" or "op") && (value is not null || config.ContainsKey(field)))
                    config[field] = value?.DeepClone();
        }
    }
}
