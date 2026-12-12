using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Skua.Core.Interfaces;
using Skua.Core.Models.Skills;
using Skua.Core.Scripts;
using Skua.Core.Skills;

namespace Mira.Skua.Tests;

public class RotationTests
{
    private readonly Dictionary<string, JsonNode?> answers = new()
    {
        ["player.state"] = "idle",
        ["flash.getGameObject:world.myAvatar.dataLeaf.intHP"] = "100",
        ["flash.getGameObject:world.myAvatar.dataLeaf.intHPMax"] = "200",
        ["flash.getGameObject:world.myAvatar.objData.intMP"] = "30",
        ["flash.getGameObject:world.myAvatar.dataLeaf.intMPMax"] = "100",
        ["skua.hasTarget:"] = true,
        ["skua.GetAuraRuleStacks:Self"] = "2.5",
        ["skua.GetAuraRuleStacks:Target"] = "0",
    };
    private readonly Offline game;
    private readonly ISkillProvider rotation;

    public RotationTests()
    {
        game = new Offline(answers);
        var bot = game.Bot();
        rotation = new AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, bot.Combat, bot.Flash);
    }

    [Fact]
    public void Only_steps_starting_with_a_digit_enter_the_cycle()
    {
        rotation.Load("| -1 | broken | 12 | | 3S | 3 H<40% | 0 |");
        Assert.Equal(4, rotation.SkillCount);
        Assert.Equal((0, 1), rotation.GetNextSkill());
        Assert.Equal((1, 3), rotation.GetNextSkill());
        Assert.Null(rotation.ShouldUseSkill(1, false));
        Assert.Equal((2, 3), rotation.GetNextSkill());
        Assert.Equal((3, 0), rotation.GetNextSkill());
        Assert.Equal((0, 1), rotation.GetNextSkill());
        Assert.Throws<ArgumentException>(() => rotation.Load("4"));
        Assert.Equal((1, 3), rotation.GetNextSkill());
        Assert.Empty(game.Calls);
        Assert.False(rotation.ShouldUseSkill(2, true));
    }

    [Fact]
    public void An_empty_rotation_has_no_next_skill()
    {
        rotation.Load("  | ? | ");
        Assert.Equal((-1, -1), rotation.GetNextSkill());
        Assert.True(rotation.ShouldUseSkill(-1, false));
        Assert.True(rotation.ShouldUseSkill(0, false));
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void Overflow_keeps_the_cycle_through_the_failing_step_without_its_rules()
    {
        Assert.Throws<OverflowException>(() => rotation.Load("1 | 3 M>40# H>2147483648#S | 4"));
        Assert.Equal(2, rotation.SkillCount);
        Assert.Equal((0, 1), rotation.GetNextSkill());
        Assert.Equal((1, 3), rotation.GetNextSkill());
        Assert.True(rotation.ShouldUseSkill(1, false));
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void A_failed_stop_does_not_rewind_the_rotation()
    {
        var offline = new Offline((_, _) => throw new InvalidOperationException());
        var bot = offline.Bot();
        var provider = new AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, bot.Combat, bot.Flash);
        provider.Load(skills: "3 | 2");
        Assert.Equal((0, 3), provider.GetNextSkill());
        Assert.Throws<InvalidOperationException>(provider.Stop);
        Assert.Equal((1, 2), provider.GetNextSkill());
        Assert.Single(offline.Calls);
    }

    [Theory]
    [InlineData("H>50%", true)]
    [InlineData("H<50%", true)]
    [InlineData("H<49%", false)]
    [InlineData("H>100#", true)]
    [InlineData("H>101#", false)]
    [InlineData("M<30#", true)]
    [InlineData("M>31%", false)]
    [InlineData("M<29%", false)]
    [InlineData("H>50% M<30#", true)]
    [InlineData("H>50% M<29#", false)]
    [InlineData("H>51% oR M<30#", true)]
    [InlineData("H>51% OR M<29#", false)]
    [InlineData("H>51% OR WW0", false)]
    [InlineData("WW0", true)]
    [InlineData("H>=90%", true)]
    [InlineData("H>-5%", true)]
    [InlineData("H>51", false)]
    [InlineData("m20", false)]
    [InlineData("malformed", true)]
    [InlineData("MA>rain", true)]
    [InlineData("""A>"" 1 TARGET""", true)]
    public void Failed_conditions_block_unless_the_step_can_be_skipped(string rules, bool passes)
    {
        rotation.Load($"1 {rules} | 2 {rules}S");
        Assert.Equal(passes, rotation.ShouldUseSkill(0, true));
        Assert.Equal(passes, rotation.ShouldUseSkill(0, false));
        Assert.Equal(passes ? true : (bool?)null, rotation.ShouldUseSkill(1, true));
        game.Calls.Clear();
        Assert.Null(rotation.ShouldUseSkill(1, false));
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void Every_combination_of_health_and_counter_rules_keeps_its_own_skip_policy()
    {
        rotation.Load("""
            1 H>50% A<"Counter Attack" 0 TARGET | 2 H>50% OR A<"Counter Attack" 0 TARGET |
            3 H>50% A<"Counter Attack" 0 TARGETS | 4 H>50% OR A<"Counter Attack" 0 TARGETS
            """);
        foreach (var (hp, counter, expected) in new (string, string, bool?[])[]
        {
            ("99", "1", [false, false, null, null]),
            ("99", "0", [false, true, null, true]),
            ("100", "1", [false, true, null, true]),
            ("100", "0", [true, true, true, true]),
        })
        {
            answers["flash.getGameObject:world.myAvatar.dataLeaf.intHP"] = hp;
            answers["skua.GetAuraRuleStacks:Target"] = counter;
            Assert.Equal(expected, Enumerable.Range(0, 4).Select(i => rotation.ShouldUseSkill(i, true)));
        }
    }

    [Theory]
    [InlineData("1", 0)]
    [InlineData("1 H>50%", 3)]
    [InlineData("1 H>100#", 2)]
    [InlineData("1 M>30%", 3)]
    [InlineData("1 M>30#", 2)]
    [InlineData("1 H>51% M<30%", 3)]
    [InlineData("1 H>50% M<30%", 6)]
    public void A_comparison_reads_each_needed_stat_once(string text, int calls)
    {
        rotation.Load(text);
        rotation.ShouldUseSkill(0, true);
        Assert.Equal(calls, game.Calls.Count);
    }

    [Fact]
    public void Percentages_truncate_after_division()
    {
        answers["flash.getGameObject:world.myAvatar.dataLeaf.intHP"] = "2";
        answers["flash.getGameObject:world.myAvatar.dataLeaf.intHPMax"] = "3";
        answers["flash.getGameObject:world.myAvatar.objData.intMP"] = "29";
        rotation.Load("1 H<66% | 2 M>29%");
        Assert.True(rotation.ShouldUseSkill(0, true));
        Assert.False(rotation.ShouldUseSkill(1, true));
    }

    [Fact]
    public void Missing_stats_and_player_death_are_distinct_from_a_failed_threshold()
    {
        answers["flash.getGameObject:world.myAvatar.dataLeaf.intHP"] = "0";
        answers["flash.getGameObject:world.myAvatar.dataLeaf.intMPMax"] = "0";
        rotation.Load("1 H<50#S | 2 M<50%S | 3 M<50#");
        Assert.Null(rotation.ShouldUseSkill(0, true));
        Assert.Null(rotation.ShouldUseSkill(1, true));
        Assert.True(rotation.ShouldUseSkill(2, true));

        answers["player.state"] = "dead";
        game.Calls.Clear();
        Assert.False(rotation.ShouldUseSkill(0, true));
        Assert.Single(game.Calls);
    }

    [Theory]
    [InlineData("A>ward.5", true, "Self:ward")]
    [InlineData("""A>"ward" 3.2.2 TARGET""", true, "Target:ward")]
    [InlineData("""MA>"ward" 3.2.2 TARGET""", true, "Target:ward")]
    [InlineData("""A>"Fire OR Ice" 2.5""", true, "Self:fire or ice")]
    [InlineData("""A<"Fire OR Ice" 2.4""", false, "Self:fire or ice")]
    [InlineData("""A<"Counter Attack" 0 TARGET""", true, "Target:counter attack")]
    [InlineData("""A>"Counter Attack" 1 TARGET""", false, "Target:counter attack")]
    [InlineData("""MA>"Wind" 3& MA<"Fog" 0 TARGET""", false, "Self:wind")]
    [InlineData("""MA>"Wind" 2: MA>"Fog" 1 TARGET""", true, "Self:wind")]
    [InlineData("""MA>"Wind" 3: MA<"Fog" 0 TARGET""", true, "Self:wind,Target:fog")]
    [InlineData("""MA<"Fog" 0 TARGET& MA>"Wind" 3""", false, "Target:fog,Self:wind")]
    [InlineData("""H>51% OR MA<"Fog" 0 TARGET& MA>"Wind" 2""", true, "Target:fog,Self:wind")]
    [InlineData("""A>"He said \"OR\"" 3 OR A>"Wind" 2""", true, "Self:he said \"or\",Self:wind")]
    public void Aura_groups_short_circuit_and_use_one_stack_read_per_checked_aura(string rules, bool passes, string reads)
    {
        rotation.Load("3 " + rules);
        Assert.Equal(passes, rotation.ShouldUseSkill(0, true));
        Assert.Equal(reads.Split(','), game.Calls.Where(call => (string?)call["function"] == "skua.GetAuraRuleStacks")
            .Select(call => $"{call["args"]![0]}:{call["args"]![1]}"));
    }

    [Fact]
    public void A_leading_decimal_is_part_of_the_stack_count()
    {
        rotation.Load("1 A>ward.5");
        answers["skua.GetAuraRuleStacks:Self"] = "0.49";
        Assert.False(rotation.ShouldUseSkill(0, true));
        answers["skua.GetAuraRuleStacks:Self"] = "0.5";
        Assert.True(rotation.ShouldUseSkill(0, true));
    }

    [Fact]
    public void Party_health_requires_a_known_cell()
    {
        answers["flash.getGameObject:world.uoTree"] = """
            {"a":{"strFrame":"","intHP":1,"intHPMax":100},
             "b":{"intHP":2,"intHPMax":100}}
            """;
        rotation.Load("1 PH<50%");
        Assert.False(rotation.ShouldUseSkill(0, true));
        answers["flash.getGameObject:world.strFrame"] = "\"\"";
        Assert.False(rotation.ShouldUseSkill(0, true));
    }

    [Fact]
    public void A_missing_target_counts_as_zero_stacks_without_an_aura_read()
    {
        answers["skua.hasTarget:"] = false;
        rotation.Load("""1 A<"Ward" 0 TARGET | 2 A>"Ward" 1 TARGETS""");
        Assert.True(rotation.ShouldUseSkill(0, true));
        Assert.Null(rotation.ShouldUseSkill(1, true));
        Assert.Equal(4, game.Calls.Count);
    }

    [Fact]
    public void Party_rules_consider_any_living_player_in_the_current_cell()
    {
        answers["flash.getGameObject:world.strFrame"] = "\"Cove\"";
        answers["flash.getGameObject:world.uoTree"] = """
            {"a":{"strFrame":"cove","intHP":2,"intHPMax":3},
             "b":{"strFrame":"Cove","intHP":80,"intHPMax":100},
             "c":{"strFrame":"Cove","intHP":0,"intHPMax":100},
             "d":{"strFrame":"Pier","intHP":1,"intHPMax":100}}
            """;
        rotation.Load("1 PH<66% | 2 PH<65% | 3 PH>80# | 4 PH<2#");
        Assert.True(rotation.ShouldUseSkill(0, true));
        Assert.Equal(3, game.Calls.Count);
        Assert.False(rotation.ShouldUseSkill(1, true));
        Assert.True(rotation.ShouldUseSkill(2, true));
        Assert.True(rotation.ShouldUseSkill(3, true));
    }

    [Fact]
    public void Changes_and_loss_restart_the_cycle_once_and_death_forgets_the_target()
    {
        rotation.Load("4 | 1 | 2");
        Assert.False(rotation.OnTargetReset());
        Assert.Empty(game.Calls);
        rotation.ResetOnTarget = true;
        answers["skua.getTargetMonster:"] = """{"MonMapID":3,"MonID":8}""";
        Assert.False(rotation.OnTargetReset());
        Assert.Equal(2, game.Calls.Count);
        Assert.Equal((0, 4), rotation.GetNextSkill());
        Assert.False(rotation.OnTargetReset());
        Assert.Equal((1, 1), rotation.GetNextSkill());
        answers["skua.getTargetMonster:"] = """{"MonMapID":4,"MonID":8}""";
        Assert.True(rotation.OnTargetReset());
        Assert.Equal((0, 4), rotation.GetNextSkill());
        answers["skua.getTargetMonster:"] = """{"MonMapID":4,"MonID":8,"strMonName":"Mist"}""";
        Assert.True(rotation.OnTargetReset());
        answers["skua.getTargetMonster:"] = """{"MonMapID":4,"MonID":8,"strMonName":"mist"}""";
        Assert.True(rotation.OnTargetReset());
        answers["skua.hasTarget:"] = false;
        Assert.True(rotation.OnTargetReset());
        Assert.False(rotation.OnTargetReset());
        Assert.Equal((0, 4), rotation.GetNextSkill());
        answers["skua.hasTarget:"] = true;
        Assert.False(rotation.OnTargetReset());
        Assert.Equal((1, 1), rotation.GetNextSkill());
        game.Calls.Clear();
        rotation.OnPlayerDeath();
        Assert.Empty(game.Calls);
        answers["skua.getTargetMonster:"] = """{"MonMapID":4,"MonID":9}""";
        Assert.False(rotation.OnTargetReset());
        Assert.Equal((0, 4), rotation.GetNextSkill());
        game.Calls.Clear();
        rotation.Stop();
        Assert.Equal(["cancelAutoAttack", "cancelTarget"], game.Calls.Select(call => (string?)call["op"]));
        Assert.Equal((0, 4), rotation.GetNextSkill());
    }

    [Fact]
    public void Class_mode_chooses_the_rotation_and_reset_policy_without_equipping()
    {
        var skills = Assert.IsType<ScriptSkill>(game.Bot().Skills);
        skills.AdvancedSkillContainer = new AdvancedSkills("")
        {
            LoadedSkills = [
                new("Gale", "1", classUseMode: "Base"),
                new("Gale", "3S | 2", 7, ClassUseMode.Solo, SkillUseMode.WaitForCooldown, true),
            ],
        };
        skills.LoadAdvanced("gale", "solo", false);
        var selected = skills.OverrideProvider!;
        Assert.Equal(SkillUseMode.WaitForCooldown, skills.SkillUseMode);
        Assert.True(selected.ResetOnTarget);
        Assert.Equal((0, 3), selected.GetNextSkill());
        Assert.Null(selected.ShouldUseSkill(0, false));
        Assert.Equal((1, 2), selected.GetNextSkill());
        Assert.Empty(game.Calls);
    }
}
