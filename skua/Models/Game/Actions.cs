using Newtonsoft.Json;

namespace Skua.Core.Models;

[Flags]
public enum HuntPriorities
{
    None = 0,
    LowHP = 1,
    HighHP = 2,
    Close = 4,
}

public enum GameActions
{
    LoadShop = 0,
    LoadEnhShop = 1,
    LoadHairShop = 2,
    EquipItem = 3,
    UnequipItem = 4,
    BuyItem = 5,
    SellItem = 6,
    GetMapItem = 7,
    TryQuestComplete = 8,
    AcceptQuest = 9,
    DoIA = 10,
    Rest = 11,
    Who = 12,
    Transfer = 13,
}

public readonly struct GameActionLock
{
    [JsonProperty("cd")] public long CD { get; private init; }
    [JsonProperty("ts")] public long TS { get; private init; }
}
