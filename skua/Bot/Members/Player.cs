using System.Drawing;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;
using Skua.Core.Models.Monsters;
using Skua.Core.Models.Players;
using Skua.Core.Models.Skills;

namespace Mira.Skua.Bot.Members;

public sealed class Player(Game game, Paths paths, IFlashUtil flash) : IScriptPlayer
{
    private IScriptPlayer Self => this;

    public string Guild => paths.Get<string>("world.myAvatar.objData.guild.Name", null!);
    public int ID => paths.Get<int>("world.myAvatar.uid");
    public int XP => paths.Get<int>("world.myAvatar.objData.intExp");
    public int RequiredXP => paths.Get<int>("world.myAvatar.objData.intExpToLevel");
    public int AccessLevel
    {
        get => paths.Get<int>("world.myAvatar.objData.intAccessLevel");
        set => paths.Set("world.myAvatar.objData.intAccessLevel", value);
    }
    public string Cell => paths.Get("world.strFrame", string.Empty);
    public string Pad => paths.Get("world.strPad", string.Empty);
    public string ServerIP => paths.Static("serverIP", string.Empty);
    public int State
    {
        get
        {
            try
            {
                return game.Request("player", "state")?.GetValue<string>() switch
                {
                    "idle" => 1,
                    "combat" => 2,
                    _ => 0,
                };
            }
            catch (MiraException)
            {
                return 0;
            }
        }
    }
    public bool LoggedIn => game.Request("auth", "loggedIn")?.GetValue<bool>() ?? false;
    public bool Playing => Self.Alive;
    public string Username => paths.Static<string>("loginInfo.strUsername", null!);
    public string Password => paths.Static<string>("loginInfo.strPassword", null!);
    public bool Kicked => flash.Call<bool>("isKicked");
    public bool IsMember => game.Request("player", "member")?.GetValue<bool>() ?? false;
    public int Health => paths.Get<int>("world.myAvatar.dataLeaf.intHP");
    public int MaxHealth => paths.Get<int>("world.myAvatar.dataLeaf.intHPMax");
    public int Mana => paths.Get<int>("world.myAvatar.objData.intMP");
    public int MaxMana => paths.Get<int>("world.myAvatar.dataLeaf.intMPMax");
    public int Level => paths.Get<int>("world.myAvatar.dataLeaf.intLevel");
    public int Gold => paths.Get<int>("world.myAvatar.objData.intGold");
    public int Coins => paths.Get<int>("world.myAvatar.objData.intCoins");
    public InventoryItem? CurrentClass
    {
        get
        {
            try
            {
                return flash.Call<List<InventoryItem>>("currentClassCandidates")
                    ?.Find(item => item is { Equipped: true, Category: ItemCategory.Class });
            }
            catch (Exception error) when (error is MiraException or InvalidCastException)
            {
                return null;
            }
        }
    }
    public int CurrentClassRank => paths.Get<int>("world.myAvatar.objData.iRank");
    public Monster? Target => flash.Call<Monster>("getTargetMonster") ?? new();
    public bool HasTarget => flash.Call<bool>("hasTarget");
    public bool Loaded
    {
        get
        {
            try
            {
                return flash.Call<bool>("isPlayerLoaded");
            }
            catch (MiraException)
            {
                return false;
            }
        }
    }
    public SkillInfo[]? Skills => paths.Get("world.actions.active", Array.Empty<SkillInfo>());
    public PlayerStats? Stats => paths.Get<PlayerStats>("world.myAvatar.dataLeaf.sta", null!);
    public bool AFK => paths.Get<bool>("world.myAvatar.dataLeaf.afk");
    public int X => paths.Get<int>("world.myAvatar.pMC.x");
    public int Y => paths.Get<int>("world.myAvatar.pMC.y");
    Point IScriptPlayer.Position
    {
        get
        {
            var point = game.TryRead("skua", "position") as JsonObject;
            return new(Coordinate(point?["x"]), Coordinate(point?["y"]));
        }
    }

    private static int Coordinate(JsonNode? value)
    {
        try
        {
            return value is null ? 0 : JsonConvert.DeserializeObject<int>(value.GetValue<string>());
        }
        catch (JsonException)
        {
            return 0;
        }
    }

    public int Scale
    {
        get => paths.Get<int>("world.SCALE");
        set => paths.Set("world.SCALE", value);
    }
    public int WalkSpeed
    {
        get => paths.Get("world.WALKSPEED", 8);
        set => paths.Set("world.WALKSPEED", value);
    }

    public void Goto(string name) => paths.Call("world.goto", name);

    public void SetSpawnPoint(string cell, string pad) => game.Request("world", "setSpawnPoint", new { cell, pad });

    public void WalkTo(int x, int y, int speed = 8) =>
        game.Request("player", "walkTo", speed == 8 ? new { x, y } : new { x, y, speed });

    public void Rest(bool full = false) => game.Request("player", "rest", new { untilFull = full });
}
