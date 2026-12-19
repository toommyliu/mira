using System.Drawing;
using Skua.Core.Models.Factions;
using Skua.Core.Models.Items;
using Skua.Core.Models.Monsters;
using Skua.Core.Models.Players;
using Skua.Core.Models.Skills;

namespace Skua.Core.Interfaces;

public interface IScriptPlayer
{
    int ID { get; }
    string Username { get; }
    string Password { get; }
    string Guild { get; }
    string ServerIP { get; }
    bool IsMember { get; }
    int AccessLevel { get; set; }

    bool LoggedIn { get; }
    bool Loaded { get; }
    bool Playing { get; }
    bool Kicked { get; }
    bool AFK { get; }
    int State { get; }
    bool Alive => State > 0;
    bool InCombat => State == 2;

    int Level { get; }
    int XP { get; }
    int RequiredXP { get; }
    int Gold { get; }
    int Coins { get; }
    int Health { get; }
    int MaxHealth { get; }
    int Mana { get; }
    int MaxMana { get; }
    PlayerStats? Stats { get; }
    InventoryItem? CurrentClass { get; }
    int CurrentClassRank { get; }
    SkillInfo[]? Skills { get; }
    bool HasTarget { get; }
    Monster? Target { get; }
    void Rest(bool full = false);

    string Cell { get; }
    string Pad { get; }
    int X { get; }
    int Y { get; }
    Point Position => new(X, Y);
    int WalkSpeed { get; set; }
    int Scale { get; set; }
    void WalkTo(int x, int y, int speed = 8);
    void Goto(string name);
    void SetSpawnPoint(string cell, string pad);
    void SetSpawnPoint() => SetSpawnPoint(Cell, Pad);
}

public interface IScriptFaction
{
    List<Faction> FactionList { get; }

    int GetRank(int id) => FactionList.FirstOrDefault(faction => faction.ID == id)?.Rank ?? 0;
    int GetRank(string name) => FactionList.FirstOrDefault(faction =>
        string.Equals(faction.Name, name, StringComparison.OrdinalIgnoreCase))?.Rank ?? 0;

    bool HasRank(int id, int rank = 1) => GetRank(id) >= rank;
    bool HasRank(string name, int rank = 1) => GetRank(name) >= rank;
}
