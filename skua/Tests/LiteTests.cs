using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Skua.Core.Interfaces;

namespace Mira.Skua.Tests;

public class LiteTests
{
    [Theory]
    [InlineData(nameof(IScriptLite.AurasUI), "bAuras")]
    [InlineData(nameof(IScriptLite.BattlePets), "bBattlepet")]
    [InlineData(nameof(IScriptLite.CharacterSelectScreen), "bCharSelect")]
    [InlineData(nameof(IScriptLite.ChatFilter), "bChatFilter")]
    [InlineData(nameof(IScriptLite.ChatUI), "bChatUI")]
    [InlineData(nameof(IScriptLite.ColorSets), "bColorSets")]
    [InlineData(nameof(IScriptLite.CustomDropsUI), "bCustomDrops")]
    [InlineData(nameof(IScriptLite.Debugger), "bDebugger")]
    [InlineData(nameof(IScriptLite.DisableAuraAnimations), "bDisAuraAnim")]
    [InlineData(nameof(IScriptLite.DisableChatScrolling), "bDisChatScroll")]
    [InlineData(nameof(IScriptLite.DisableDamageNumbers), "bDisDmgDisplay")]
    [InlineData(nameof(IScriptLite.DisableDamageStrobe), "bDisDmgStrobe")]
    [InlineData(nameof(IScriptLite.DisableMonsterAnimation), "bDisMonAnim")]
    [InlineData(nameof(IScriptLite.DisableQuestPopup), "bDisQPopup")]
    [InlineData(nameof(IScriptLite.DisableQuestTracker), "bDisQTracker")]
    [InlineData(nameof(IScriptLite.DisableSelfAnimation), "bDisSelfMAnim")]
    [InlineData(nameof(IScriptLite.DisableSkillAnimation), "bDisSkillAnim")]
    [InlineData(nameof(IScriptLite.DisableSoundFx), "bDisSoundFX")]
    [InlineData(nameof(IScriptLite.DisableWeaponAnimation), "bDisWepAnim")]
    [InlineData(nameof(IScriptLite.DraggableDrops), "bDraggable")]
    [InlineData(nameof(IScriptLite.FreezeMonsterPosition), "bFreezeMons")]
    [InlineData(nameof(IScriptLite.HideGroundItems), "bDisGround")]
    [InlineData(nameof(IScriptLite.HideHealingBubbles), "bDisHealBubble")]
    [InlineData(nameof(IScriptLite.HidePlayerNames), "bHideNames")]
    [InlineData(nameof(IScriptLite.HidePlayers), "bHidePlayers")]
    [InlineData(nameof(IScriptLite.HideUI), "bHideUI")]
    [InlineData(nameof(IScriptLite.InvisibleMonsters), "bHideMons")]
    [InlineData(nameof(IScriptLite.QuestPinner), "bQuestPin")]
    [InlineData(nameof(IScriptLite.QuestProgressNotifications), "bQuestNotif")]
    [InlineData(nameof(IScriptLite.ReacceptQuest), "bReaccept")]
    [InlineData(nameof(IScriptLite.ShowMonsterType), "bMonsType")]
    [InlineData(nameof(IScriptLite.SmoothBackground), "bSmoothBG")]
    [InlineData(nameof(IScriptLite.StaticPlayerArt), "bCachePlayers")]
    [InlineData(nameof(IScriptLite.UntargetDead), "bUntargetDead")]
    [InlineData(nameof(IScriptLite.UntargetSelf), "bUntargetSelf")]
    [InlineData(nameof(IScriptLite.VisualSkillCooldowns), "bSkillCD")]
    [InlineData(nameof(IScriptLite.DebugPacket), "dOptions", "debugPacket")]
    [InlineData(nameof(IScriptLite.DisableRedWarning), "dOptions", "disRed")]
    [InlineData(nameof(IScriptLite.HideGuildNamesOnly), "dOptions", "hideGuild")]
    [InlineData(nameof(IScriptLite.HideYourNameOnly), "dOptions", "hideSelf")]
    [InlineData(nameof(IScriptLite.QuantityWarnings), "dOptions", "termsAgree")]
    [InlineData(nameof(IScriptLite.ShowNameTags), "dOptions", "showNames")]
    [InlineData(nameof(IScriptLite.ShowShadows), "dOptions", "showShadows")]
    [InlineData(nameof(IScriptLite.ShowYourAuraAnimationOnly), "dOptions", "auraAnimSelf")]
    [InlineData(nameof(IScriptLite.ShowYourGroundItemOnly), "dOptions", "groundSelf")]
    public void A_flag_reads_and_writes_its_game_field_once_per_access(string name, string field, string? key = null)
    {
        var game = new Offline((_, _) => "true");
        var lite = game.Bot().Lite;
        var flag = typeof(IScriptLite).GetProperty(name)!;

        Assert.True((bool)flag.GetValue(lite)!);
        flag.SetValue(lite, true);
        flag.SetValue(lite, false);

        var path = $"litePreference.data.{field}";
        Assert.Collection(game.Calls,
            read => Check(read, key is null ? "getGameObject" : "getGameObjectKey", key is null ? [path] : [path, key]),
            on => Check(on, key is null ? "setGameObject" : "setGameObjectKey", key is null ? [path, true] : [path, key, true]),
            off => Check(off, key is null ? "setGameObject" : "setGameObjectKey", key is null ? [path, false] : [path, key, false]));
    }

    [Fact]
    public void Quest_log_turn_ins_are_local_to_the_bot()
    {
        var game = new Offline();
        var lite = game.Bot().Lite;
        Assert.False(lite.QuestLogTurnIns);
        lite.QuestLogTurnIns = true;
        Assert.True(lite.QuestLogTurnIns);
        Assert.False(game.Bot().Lite.QuestLogTurnIns);
        Assert.Empty(game.Calls);
    }

    [Fact]
    public void Custom_preferences_keep_their_spelling_and_value_type()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["flash.getGameObject:litePreference.data.iZoom"] = "85",
            ["flash.getGameObjectKey:litePreference.data.dOptions"] = "\"Sage\"",
        });
        var lite = game.Bot().Lite;

        Assert.Equal(85, lite.Get<int>("iZoom"));
        Assert.Equal("Sage", lite.Get<string>("dOptions[\"Theme\"]"));
        lite.Set("iZoom", 75);
        lite.Set<string?>("dOptions[\"Theme\"]", null);

        Assert.Collection(game.Calls,
            zoom => Check(zoom, "getGameObject", ["litePreference.data.iZoom"]),
            theme => Check(theme, "getGameObjectKey", ["litePreference.data.dOptions", "Theme"]),
            zoom => Check(zoom, "setGameObject", ["litePreference.data.iZoom", 75]),
            theme => Check(theme, "setGameObjectKey", ["litePreference.data.dOptions", "Theme", null]));
    }

    [Fact]
    public void A_failed_read_returns_the_type_default_and_a_failed_write_reaches_the_script()
    {
        var game = new Offline((_, _) => throw new MiraException("Offline"));
        var lite = game.Bot().Lite;

        Assert.False(lite.HidePlayers);
        Assert.Null(lite.Get<string>("label"));
        Assert.Equal(0, lite.Get<int>("count"));
        Assert.Throws<MiraException>(() => lite.QuantityWarnings = false);
        Assert.Equal(4, game.Calls.Count);
    }

    private static void Check(JsonObject call, string function, JsonArray args)
    {
        Assert.Equal($"flash.{function}", call["function"]?.ToString());
        Assert.Equal(args.ToJsonString(), call["args"]?.ToJsonString());
    }
}
