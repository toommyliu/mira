using System.Collections.Concurrent;
using System.Globalization;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Skua.Core.Models.Skills;
using Skua.Core.Skills;

namespace Mira.Skua.Tests;

sealed class Fight
{
    private readonly ManualResetEventSlim dead = new();

    public bool TargetAlive
    {
        get => !dead.IsSet;
        set { if (value) dead.Reset(); else dead.Set(); }
    }

    public int SkillListFailures;

    public ConcurrentDictionary<int, bool> Unusable { get; } = new();

    public ConcurrentQueue<int> Used { get; } = new();

    public JsonNode? Answer(string key, JsonObject request) => key switch
    {
        "skua.skillTurn:false" => Turn(ready: TargetAlive),
        "skua.skillTurn:true" => Turn(),
        "skua.isPlayerLoaded:" => true,
        "player.state" => "idle",
        "flash.getGameObject:world.strFrame" => "\"Enter\"",
        "skua.hasTarget:" => TargetAlive,
        "skua.wait" => dead.Wait(TimeSpan.FromSeconds(5)),
        "skua.getTargetMonster:" => TargetAlive ? Frogzard : "null",
        "flash.getGameObject:world.actions.active" when Interlocked.Decrement(ref SkillListFailures) >= 0 => throw new InvalidOperationException("Mira refused the read."),
        "flash.getGameObject:world.actions.active" => """[{"isOK":true},{"isOK":true},{"isOK":true},{"isOK":true},{"isOK":true}]""",
        "skua.availableMonsters:" => $"[{Frogzard}]",
        "skua.globalCooldownRemaining:" => 0,
        "skua.getMonsters:" => Listed(),
        "combat.attack" => Attacked(request),
        "combat.canUseSkill" => !Unusable.ContainsKey(Skill(request)),
        "combat.skillCooldown" => 0,
        "combat.useSkill" => Use(Skill(request)),
        _ => null,
    };

    public static JsonNode Turn(bool ready = true, int cooldown = 0, int rank = 1) =>
        new JsonObject { ["alive"] = true, ["ready"] = ready, ["cooldown"] = (double)cooldown, ["rank"] = (double)rank };

    public ConcurrentQueue<int> Attacks { get; } = new();

    public Action? Listing;

    private string Listed()
    {
        Listing?.Invoke();
        return $"[{Frogzard}]";
    }

    private string Frogzard => $$"""{"MonMapID":1,"MonID":2,"intHP":{{(TargetAlive ? 100 : 0)}},"intState":{{(TargetAlive ? 1 : 0)}},"strMonName":"Frogzard","strFrame":"Enter"}""";

    private bool Attacked(JsonObject request)
    {
        Attacks.Enqueue(request["query"] is JsonObject query ? query["monMapId"]!.GetValue<int>() : 0);
        return true;
    }

    private static int Skill(JsonObject request) => request["skill"]!.GetValue<int>();

    private bool Use(int skill)
    {
        Used.Enqueue(skill);
        return true;
    }
}

public class SkillTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    [Fact]
    public void Skills_use_combat_and_only_the_target_override_needs_the_skua_callback()
    {
        var game = new Offline((key, request) => key switch
        {
            "combat.canUseSkill" when (int?)request["skill"] == 1 => true,
            "combat.useSkill" when (int?)request["skill"] == 2 => true,
            "combat.skillCooldown" when (int?)request["skill"] == 3 => 750,
            "skua.canUseSkill:4" when (bool?)request["args"]![1] == true => "true",
            _ => null,
        });
        var bot = game.Bot();

        Assert.True(bot.Skills.CanUseSkill(1));
        Assert.True(bot.Skills.UseSkill(2));
        Assert.Equal(750, bot.Skills.SkillCooldownRemaining(3));
        Assert.True(bot.Flash.Call<bool>("canUseSkill", 4, true));
        Assert.Equal(4, game.Calls.Count);
    }

    [Fact]
    public void A_rotation_uses_its_skills_in_turn_until_stopped()
    {
        var fight = new Fight();
        var bot = new Offline(fight.Answer).Bot();

        bot.Skills.StartAdvanced("1 | 2 | 3", -1, SkillUseMode.UseIfAvailable);
        Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 6, Patience));
        bot.Skills.Stop();

        Assert.Equal([1, 2, 3, 1, 2, 3], fight.Used.Take(6));
        Assert.False(bot.Skills.TimerRunning);
        var used = fight.Used.Count;
        Thread.Sleep(300);
        Assert.Equal(used, fight.Used.Count);
    }

    [Theory]
    [InlineData(false, 5)]
    [InlineData(true, 7)]
    public void A_turn_only_checks_the_steps_it_needs(bool skipFirst, int requests)
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var skills = game.Bot().Skills;
        if (skipFirst)
            fight.Unusable[1] = true;

        skills.SkillInterval = 20;
        skills.StartAdvanced("1 | 2");
        try
        {
            Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 5, Patience));
        }
        finally
        {
            skills.Stop();
        }

        var uses = game.Calls.Select((call, index) => (call, index))
            .Where(entry => (string?)entry.call["op"] == "useSkill").Select(entry => entry.index).ToArray();
        Assert.Equal(skipFirst ? [2, 2, 2, 2, 2] : new[] { 1, 2, 1, 2, 1 }, fight.Used.Take(5));
        Assert.All(uses.Zip(uses.Skip(1)), pair => Assert.Equal(requests, pair.Second - pair.First));
    }

    [Fact]
    public void A_failed_read_does_not_stop_the_timer()
    {
        var fight = new Fight { SkillListFailures = 1 };
        var bot = new Offline(fight.Answer).Bot();

        bot.Skills.StartAdvanced("1 | 2", -1, SkillUseMode.UseIfAvailable);
        Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 2, Patience));
        bot.Skills.Stop();

        Assert.Equal([1, 2], fight.Used.Take(2));
    }

    [Fact]
    public void Use_if_available_passes_over_a_skill_that_cannot_be_used()
    {
        var fight = new Fight();
        fight.Unusable[2] = true;
        var bot = new Offline(fight.Answer).Bot();

        bot.Skills.StartAdvanced("1 | 2 | 3", -1, SkillUseMode.UseIfAvailable);
        Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 4, Patience));
        bot.Skills.Stop();

        Assert.Equal([1, 3, 1, 3], fight.Used.Take(4));
    }

    [Fact]
    public void A_kill_attacks_and_leaves_the_skills_to_the_timer()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var bot = game.Bot();
        bot.Skills.StartAdvanced("1 | 2", -1, SkillUseMode.UseIfAvailable);

        var kill = Task.Run(() => bot.Kill.Monster("Frogzard"));
        Assert.True(SpinWait.SpinUntil(() => fight.Used.Count >= 2, Patience));
        fight.TargetAlive = false;
        Assert.True(kill.Wait(Patience));
        bot.Skills.Stop();

        Assert.Contains(game.Calls, call => call["op"]?.ToString() == "attack");
        Assert.DoesNotContain(game.Calls, call => call["op"]?.ToString() == "kill");
    }

    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    public void A_hunt_by_map_or_monster_id_attacks_the_map_id_until_the_target_dies(int id)
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var bot = game.Bot();

        var hunt = Task.Run(() => bot.Hunt.Monster(id));
        Assert.True(SpinWait.SpinUntil(() => !fight.Attacks.IsEmpty, Patience));
        Assert.False(hunt.Wait(TimeSpan.FromMilliseconds(300)));
        fight.TargetAlive = false;

        Assert.True(hunt.Wait(Patience));
        Assert.All(fight.Attacks, id => Assert.Equal(1, id));
        Assert.DoesNotContain(game.Calls, call => (string?)call["function"] == "skua.jumpCorrectRoom");
    }

    [Fact]
    public void A_hunt_ends_when_its_token_is_cancelled()
    {
        var fight = new Fight();
        var bot = new Offline(fight.Answer).Bot();
        using var cancel = new CancellationTokenSource();

        var hunt = Task.Run(() => bot.Hunt.Monster("Frogzard", cancel.Token));
        Assert.True(SpinWait.SpinUntil(() => !fight.Attacks.IsEmpty, Patience));
        cancel.Cancel();

        Assert.True(hunt.Wait(Patience));
        var attacks = fight.Attacks.Count;
        bot.Hunt.Monster(1, cancel.Token);
        Assert.Equal(attacks, fight.Attacks.Count);
    }

    [Fact]
    public void A_hunt_cancelled_while_it_looks_for_the_monster_does_not_move()
    {
        var fight = new Fight();
        var game = new Offline(fight.Answer);
        var bot = game.Bot();
        using var cancel = new CancellationTokenSource();
        fight.Listing = cancel.Cancel;

        bot.Hunt.Monster(1, cancel.Token);

        Assert.DoesNotContain(game.Calls, call => call["op"]?.ToString() is "hunt" or "attack");
    }

    [Fact]
    public void Class_rotations_read_as_Skua_writes_them()
    {
        var path = Path.Combine(Path.GetTempPath(), $"mira-skills-{Guid.NewGuid():N}.json");
        File.WriteAllText(path, """
            {"ArchMage":{"Base":{"skillUseMode":"WaitForCooldown","skillTimeout":100,"skills":[
              {"skillId":1,"rules":[{"type":"Aura","value":0.5,"comparison":"less","auraName":"incinerate","auraTarget":"target"}]},
              {"skillId":4,"rules":[{"type":"Health","value":70,"comparison":"greater","isPercentage":true},{"type":"Mana","value":70,"comparison":"less","isPercentage":true}]},
              {"skillId":2,"skipOnMatch":true,"rules":[{"type":"Wait","timeout":250}]},
              {"skillId":5,"isMultiAura":true,"multiAuraOperator":"OR","rules":[
                {"type":"MultiAura","value":3,"comparison":"greater","auraName":"Fire"},
                {"type":"MultiAura","value":1,"comparison":"less","auraName":"Ice","auraTarget":"target"}]},
              {"skillId":3}]}}}
            """);
        var previous = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
            var skill = Assert.Single(new AdvancedSkills(path).LoadedSkills);

            Assert.Equal("ArchMage", skill.ClassName);
            Assert.Equal(ClassUseMode.Base, skill.ClassUseMode);
            Assert.Equal(SkillUseMode.WaitForCooldown, skill.SkillUseMode);
            Assert.Equal("""1 A<"incinerate" 0.5 TARGET | 4 H>70% M<70% | 2 WW250S | 5 MA>"Fire" 3: MA<"Ice" 1 TARGET | 3""", skill.Skills);
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
            File.Delete(path);
        }
    }

    [Fact]
    public void Every_class_rotation_in_the_scripts_loads()
    {
        var home = Environment.GetEnvironmentVariable("MIRA_SKUA_TEST_HOME");
        Assert.SkipWhen(home is null, "Set MIRA_SKUA_TEST_HOME to a folder with a Skua Scripts checkout.");
        var path = Path.Combine(home!, "Scripts", "Skills", "AdvancedSkills.json");
        var config = System.Text.Json.JsonSerializer.Deserialize<AdvancedSkillsConfigJson>(File.ReadAllText(path))!;
        var bot = Offline.Bot();

        var loaded = new AdvancedSkills(path).LoadedSkills;

        Assert.Equal(config.Values.Sum(modes => modes.Count), loaded.Count);
        foreach (var skill in loaded)
        {
            var provider = new AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, bot.Combat, bot.Flash);
            provider.Load(skill.Skills);
            Assert.Equal(config[skill.ClassName][skill.ClassUseMode.ToString()].Skills.Count, provider.SkillCount);
        }
    }
}
