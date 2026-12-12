using Skua.Core.Interfaces;
using Skua.Core.Models.Items;
using Skua.Core.Models.Players;

namespace Mira.Skua.Bot.Members;

public sealed class Map(Game game, Paths paths, IFlashUtil flash, Func<IScriptInterface> bot) : IScriptMap
{
    private IScriptOption Options => bot().Options;

    public string LastMap { get; set; } = string.Empty;
    public bool Loading => paths.Get("world.mapLoadInProgress", false);
    public string FilePath { get; set; } = string.Empty;
    public string FileName => string.IsNullOrEmpty(FilePath) ? string.Empty : FilePath.Split('/', '\\').Last();
    public string Name => paths.Get("world.strMapName", string.Empty, "world");
    public string FullName => Loaded
        ? paths.Get<string>("ui.mcInterface.areaList.title.t1.text", null!)?.Split(' ').Last().Replace("\"", string.Empty) ?? string.Empty
        : string.Empty;
    public bool Loaded => !Loading && flash.IsNull("mcConnDetail.stage");
    public int RoomID => paths.Get<int>("world.curRoom");
    public int PlayerCount => paths.Get<int>("world.areaUsers.length");
    public List<string> Cells => flash.SelectArrayObjects<string>("world.map.currentScene.labels", "name");
    public List<string>? PlayerNames => paths.Get<List<string>>("world.areaUsers", []);
    public List<PlayerInfo>? Players => paths.Get<Dictionary<string, PlayerInfo>?>("world.uoTree", null)?.Values.ToList();

    public List<PlayerInfo>? CellPlayers
    {
        get
        {
            List<PlayerInfo>? players;
            try
            {
                players = flash.Call<List<PlayerInfo>>("cellPlayers");
            }
            catch
            {
                return null;
            }

            // Skua dereferences each player after the tree read succeeds.
            if (players?.Contains(null!) == true)
                throw new NullReferenceException();
            return players;
        }
    }

    public void Reload() => paths.Call("world.reloadCurrentMap");

    public void Join(string map, string cell = "Enter", string pad = "Spawn", bool ignoreCheck = false, bool autoCorrect = true)
    {
        LastMap = Name;
        if ((Options.PrivateRooms && !map.Contains('-')) || map.Contains("-1e9"))
            map = $"{map.Split('-')[0]}-{(Options.PrivateNumber > 0 ? Options.PrivateNumber : 100000)}";
        game.Request("player", "joinMap", new { map, cell, pad, rooms = new { kind = "public" } });
    }

    public void JoinPacket(string map, string cell = "Enter", string pad = "Spawn") => Join(map, cell, pad);

    public void Jump(string cell, string pad, bool autoCorrect = true, bool clientOnly = false)
    {
        flash.Call("jumpCorrectRoom", cell, pad, autoCorrect, clientOnly);
        using (var call = game.BeginCall())
            MiraBot.Sleep(Options.ActionDelay, call.Token);
        bot().Wait.ForCellChange(cell);
    }

    public void GetMapItem(int id)
    {
        bot().Sleep(Options.ActionDelay);
        game.Request("world", "mapItem", new { itemId = id });
    }

    public PlayerInfo? GetPlayer(string username) =>
        Players?.Find(other => string.Equals(other.Name, username, StringComparison.OrdinalIgnoreCase));

    public List<MapItem>? FindMapItems(bool forceRefresh = false) => throw Unsupported.Member("Map.FindMapItems");

    public void ClearMapItemsCache(string? specificMap = null) => throw Unsupported.Member("Map.ClearMapItemsCache");
}
