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

public sealed class Player(Game game, Paths paths) : IScriptPlayer
{
    private IScriptPlayer Self => this;

    public string Guild => paths.Get<string>(GamePath.Guild, null!);
    public int ID => paths.Get<int>(GamePath.PlayerId);
    public int XP => paths.Get<int>(GamePath.Experience);
    public int RequiredXP => paths.Get<int>(GamePath.ExperienceToLevel);
    public int AccessLevel
    {
        get => paths.Get<int>(GamePath.AccessLevel);
        set => paths.Set(GamePath.AccessLevel, value);
    }
    public string Cell => paths.Get(GamePath.Cell, string.Empty);
    public string Pad => paths.Get(GamePath.Pad, string.Empty);
    public string ServerIP => paths.Static(GamePath.ServerHost, string.Empty);
    public int State
    {
        get
        {
            try
            {
                return game.Send(Request.PlayerState())?.GetValue<string>() switch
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
    public bool LoggedIn => game.Send(Request.AuthLoggedIn())?.GetValue<bool>() ?? false;
    public bool Playing => Self.Alive;
    public string Username => paths.Static<string>(GamePath.Username, null!);
    public string Password => paths.Static<string>(GamePath.Password, null!);
    public bool Kicked => game.Send<bool>(Request.CallbackIsKicked());
    public bool IsMember => game.Send(Request.PlayerMember())?.GetValue<bool>() ?? false;
    public int Health => paths.Get<int>(GamePath.Health);
    public int MaxHealth => paths.Get<int>(GamePath.MaxHealth);
    public int Mana => paths.Get<int>(GamePath.Mana);
    public int MaxMana => paths.Get<int>(GamePath.MaxMana);
    public int Level => paths.Get<int>(GamePath.Level);
    public int Gold => paths.Get<int>(GamePath.Gold);
    public int Coins => paths.Get<int>(GamePath.Coins);
    public InventoryItem? CurrentClass
    {
        get
        {
            try
            {
                return game.Send<List<InventoryItem>>(Request.CallbackCurrentClassCandidates())
                    ?.Find(item => item is { Equipped: true, Category: ItemCategory.Class });
            }
            catch (Exception error) when (error is MiraException or InvalidCastException)
            {
                return null;
            }
        }
    }
    public int CurrentClassRank => paths.Get<int>(GamePath.ClassRank);
    public Monster? Target => game.Send<Monster>(Request.CallbackGetTargetMonster()) ?? new();
    public bool HasTarget => game.Send<bool>(Request.CallbackHasTarget());
    public bool Loaded
    {
        get
        {
            try
            {
                return game.Send<bool>(Request.CallbackIsPlayerLoaded());
            }
            catch (MiraException)
            {
                return false;
            }
        }
    }
    public SkillInfo[]? Skills => paths.Get(GamePath.ActiveSkills, Array.Empty<SkillInfo>());
    public PlayerStats? Stats => paths.Get<PlayerStats>(GamePath.Stats, null!);
    public bool AFK => paths.Get<bool>(GamePath.Afk);
    public int X => paths.Get<int>(GamePath.PositionX);
    public int Y => paths.Get<int>(GamePath.PositionY);
    Point IScriptPlayer.Position
    {
        get
        {
            var point = game.TryRead(Request.SkuaPosition()) as JsonObject;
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
        get => paths.Get<int>(GamePath.Scale);
        set => paths.Set(GamePath.Scale, value);
    }
    public int WalkSpeed
    {
        get => paths.Get(GamePath.WalkSpeed, 8);
        set => paths.Set(GamePath.WalkSpeed, value);
    }

    public void Goto(string name) => paths.Call("world.goto", name);

    public void SetSpawnPoint(string cell, string pad) => game.Send(Request.WorldSetSpawnPoint(cell, pad));

    public void WalkTo(int x, int y, int speed = 8) => game.Send(Request.Walk(x, y, speed));

    public void Rest(bool full = false) => game.Send(Request.PlayerRest(full));
}
