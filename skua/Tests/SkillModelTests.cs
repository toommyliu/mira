using System.Text.Json;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Newtonsoft.Json.Linq;
using Skua.Core.Models.Skills;

namespace Mira.Skua.Tests;

public class SkillModelTests
{
    [Fact]
    public void Player_skills_include_timing_and_targeting_in_one_read()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:world.actions.active"] = """
                [{"id":2,"actID":45,"damage":1.25,"icon":"fog","auto":true,"nam":" Mist ","desc":"Slow",
                  "range":500,"mp":12,"isOK":true,"anim":"Cast, Glow,,","typ":"m","tgtMin":1,"tgtMax":4,
                  "cd":2700,"lock":true,"ts":4294967296}]
                """,
        });

        var skill = Assert.Single(game.Bot().Player.Skills!);

        Assert.Equal("Skua.Core.Models", typeof(SkillInfo).Assembly.GetName().Name);
        Assert.Equal((2, 45, 1.25, "fog", true), (skill.ID, skill.ActID, skill.Damage, skill.Icon, skill.Auto));
        Assert.Equal((" Mist ", "Slow", 500, 12, true), (skill.ToString(), skill.Description, skill.Range, skill.MP, skill.IsOk));
        Assert.Equal(("m", 1, 4, 2700, true, 4294967296L),
            (skill.Type, skill.MinTargets, skill.MaxTargets, skill.Cooldown, skill.Locked, skill.LastUse));
        Assert.Equal(["Cast", " Glow", "", ""], skill.Animations);
        skill._Anim = "Pulse";
        var json = JObject.FromObject(skill);
        Assert.Equal("Pulse", (string?)json["anim"]);
        Assert.Equal("Pulse", (string?)json["Animations"]![0]);
        Assert.Single(game.Calls);
    }

    [Fact]
    public void Missing_and_empty_animation_lists_are_distinct()
    {
        var skill = new SkillInfo();
        Assert.Null(skill.Name);
        Assert.Throws<NullReferenceException>(() => skill.Animations);
        skill._Anim = "";
        Assert.Equal([""], skill.Animations);
    }

    [Fact]
    public void Mode_names_and_numbers_are_script_inputs()
    {
        string[] modes = ["Base", "Atk", "Def", "Farm", "Solo", "Supp", "Dodge", "Ultra"];
        Assert.Equal(modes, ClassUseModeExtensions.ToArray());
        for (var i = 0; i < modes.Length; i++)
        {
            var skill = new AdvancedSkill(className: "Storm", skills: "2", classUseMode: i);
            Assert.Equal(modes[i], skill.ClassUseMode.ToString());
            Assert.Equal(-1, skill.SkillTimeoutMs);
            Assert.Equal(SkillUseMode.UseIfAvailable, skill.SkillUseMode);
        }
        Assert.Equal(0, (int)SkillUseMode.UseIfAvailable);
        Assert.Equal(1, (int)SkillUseMode.WaitForCooldown);

        var parsed = new AdvancedSkill("Storm", "2", classUseMode: " ultra ", skillUseMode: "waitforcooldown");
        Assert.Equal(ClassUseMode.Ultra, parsed.ClassUseMode);
        Assert.Equal(SkillUseMode.WaitForCooldown, parsed.SkillUseMode);
        Assert.Equal((ClassUseMode)42, new AdvancedSkill("Storm", "2", classUseMode: "42").ClassUseMode);
        Assert.Throws<ArgumentException>(() => new AdvancedSkill("Storm", "2", classUseMode: "other"));
        Assert.Throws<ArgumentException>(() => new AdvancedSkill("Storm", "2", skillUseMode: "Wait for Cooldown"));
    }

    [Fact]
    public void A_rotation_displays_current_settings_and_saves_whole_ticks()
    {
        var skill = new AdvancedSkill();
        Assert.Equal("Base : Generic = 0 | 1 | 2 | 3 | 4 [Use if Available]", skill.ToString());
        Assert.Equal("Base = Generic = 0 | 1 | 2 | 3 | 4 = Use if Available", skill.SaveString);
        Assert.Equal((250, 25000), (skill.SkillTimeout, skill.SkillTimeoutMs));
        Assert.Equal(100, AdvancedSkill.TickMs);

        skill.ClassName = "Storm";
        skill.ClassUseMode = ClassUseMode.Farm;
        skill.Skills = "3 | 2";
        skill.SkillUseMode = SkillUseMode.WaitForCooldown;
        skill.ResetComboOnTargetChange = true;
        skill.SkillTimeoutMs = 201;

        Assert.Equal("Farm : Storm = 3 | 2 [Wait for Cooldown] [Reset on Target Change]", skill.ToString());
        Assert.Equal("Farm = Storm = 3 | 2 = 3", skill.SaveString);
        Assert.Equal(201, skill.SkillTimeoutMs);
        skill.SkillTimeout = int.MaxValue;
        Assert.Equal((21474837, int.MaxValue), (skill.SkillTimeout, skill.SkillTimeoutMs));
        skill.SkillTimeout = -5;
        Assert.Equal((-5, -5), (skill.SkillTimeout, skill.SkillTimeoutMs));
    }

    [Fact]
    public void A_rotation_is_keyed_by_class_and_mode_regardless_of_spelling()
    {
        var original = new AdvancedSkill("Storm", "3", classUseMode: "Solo");
        var updated = new AdvancedSkill("storm", "1", classUseMode: "Solo");
        var rotations = new HashSet<AdvancedSkill> { original };

        Assert.Equal(original, updated);
        Assert.Equal(original.GetHashCode(), updated.GetHashCode());
        Assert.False(rotations.Add(updated));
        Assert.True(rotations.Add(new AdvancedSkill("Storm", "3", classUseMode: "Farm")));
    }

    [Fact]
    public void Override_replaces_only_the_matching_class_and_mode()
    {
        var rotations = new AdvancedSkills("") { LoadedSkills = [] };
        var solo = new AdvancedSkill("Storm", "3", skillTimeout: 4, classUseMode: ClassUseMode.Solo,
            skillUseMode: SkillUseMode.WaitForCooldown, resetComboOnTargetChange: true);
        Assert.Equal(400, solo.SkillTimeoutMs);
        Assert.True(solo.ResetComboOnTargetChange);
        rotations.Add(solo);
        rotations.TryOverride(new AdvancedSkill("Storm", "4", classUseMode: "Farm"));
        var replacement = new AdvancedSkill("storm", "1", -1, "Solo", SkillUseMode.UseIfAvailable);
        rotations.TryOverride(replacement);

        Assert.Equal(2, rotations.LoadedSkills.Count);
        Assert.Same(replacement, rotations.LoadedSkills[0]);
        Assert.Equal("4", rotations.LoadedSkills[1].Skills);
    }

    [Fact]
    public void The_loader_prefers_explicit_milliseconds_and_keeps_the_rule_operator()
    {
        var path = Path.GetTempFileName();
        try
        {
            File.WriteAllText(path, """
                {"Storm":{"Dodge":{"skillTimeout":3,"skillTimeoutMs":99,"resetComboOnTargetChange":true,
                  "skills":[{"skillId":4,"ruleOperator":"OR","rules":[
                    {"type":"Health","value":25,"isPercentage":false},
                    {"type":"PartyHealth","value":80,"comparison":"greater"}]}]}}}
                """);
            var skill = Assert.Single(new AdvancedSkills(path).LoadedSkills);
            Assert.Equal(ClassUseMode.Dodge, skill.ClassUseMode);
            Assert.Equal(SkillUseMode.UseIfAvailable, skill.SkillUseMode);
            Assert.True(skill.ResetComboOnTargetChange);
            Assert.Equal((1, 99), (skill.SkillTimeout, skill.SkillTimeoutMs));
            Assert.Equal("4 H<25# OR PH>80%", skill.Skills);
        }
        finally
        {
            File.Delete(path);
        }
    }

    [Fact]
    public void Rotation_json_distinguishes_omitted_fields_from_zero_and_false()
    {
        var config = JsonSerializer.Deserialize<AdvancedSkillsConfigJson>("""
            {"Storm":{"Solo":{"skills":[{},{"rules":[{},{"timeout":0,"value":0,"isPercentage":false}]}]}}}
            """)!;
        var expected = JsonNode.Parse("""
            {"Storm":{"Solo":{"skillUseMode":"UseIfAvailable","skillTimeout":100,"skills":[
              {"skillId":0},{"skillId":0,"rules":[{"type":"None"},{"type":"None","value":0,"timeout":0,"isPercentage":false}]}
            ]}}}
            """);
        Assert.True(JsonNode.DeepEquals(expected, JsonSerializer.SerializeToNode(config)));
    }

    [Theory]
    [InlineData("or", true)]
    [InlineData("H>50%\toR\nM<20%", true)]
    [InlineData("A<\"Fire OR Ice\" 0 OR M<20%", true)]
    [InlineData("A<\"Fire OR Ice\" 0", false)]
    [InlineData("A<\"Fire \\\" OR Ice\" 0", false)]
    [InlineData("H>50% OR:M<20%", false)]
    [InlineData("H>50%OR M<20%", false)]
    public void Only_a_separate_OR_outside_aura_names_combines_rules(string rules, bool expected) =>
        Assert.Equal(expected, SkillRuleText.HasOr(rules: rules));
}
