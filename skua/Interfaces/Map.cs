using Skua.Core.Models.Items;
using Skua.Core.Models.Players;
using Skua.Core.Utils;

namespace Skua.Core.Interfaces;

public interface IScriptMap
{
    string Name { get; }
    string FullName { get; }
    string LastMap { get; set; }
    int RoomID { get; }
    List<string> Cells { get; }
    string FileName { get; }
    string FilePath { get; set; }
    bool Loading { get; }
    bool Loaded { get; }

    void Reload();
    void Join(string map, string cell = "Enter", string pad = "Spawn", bool ignoreCheck = false, bool autoCorrect = true);
    void JoinIgnore(string map) => Join(map, ignoreCheck: true);
    void JoinPacket(string map, string cell = "Enter", string pad = "Spawn");

    /// <summary>AQW handles pad placement. <paramref name="autoCorrect"/> is ignored for compatibility.</summary>
    void Jump(string cell, string pad, bool autoCorrect = true, bool clientOnly = false);

    int PlayerCount { get; }
    List<string>? PlayerNames { get; }
    List<PlayerInfo>? Players { get; }
    List<PlayerInfo>? CellPlayers { get; }
    PlayerInfo? GetPlayer(string username);

    bool PlayerExists(string name) => PlayerNames is not null &&
        PlayerNames.Contains(player => string.Equals(player, name, StringComparison.OrdinalIgnoreCase));

    bool TryGetPlayer(string username, out PlayerInfo? player)
    {
        player = GetPlayer(username);
        return player is not null;
    }

    List<MapItem>? FindMapItems(bool forceRefresh = false);
    void ClearMapItemsCache(string? specificMap = null);
    void GetMapItem(int id);

    void GetMapItem(int id, int quantity)
    {
        for (var taken = 0; taken < quantity; taken++)
            GetMapItem(id);
    }
}
