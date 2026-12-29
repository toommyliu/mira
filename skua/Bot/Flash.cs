using System.Collections.Concurrent;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Xml.Linq;
using Mira.Skua.Protocol;
using Skua.Core.Flash;
using Skua.Core.Interfaces;

namespace Mira.Skua.Bot;

public sealed class Flash(Game game) : IFlashUtil
{
    private readonly ConcurrentDictionary<int, string> links = new();
    private int lastLink;

    public event FlashCallHandler? FlashCall;

    internal bool HasCallHandlers => FlashCall is not null;

    public void Raise(string function, params object[] args) => Faults.Invoke(nameof(FlashCall), FlashCall, function, args);

    public void InitializeFlash() { }

    public string? Call(string function, params object[] args) => (string?)Call(function, typeof(string), args);

    public T? Call<T>(string function, params object[] args) => (T?)Call(function, typeof(T), args);

    public object? Call(string function, Type type, params object[] args) => function switch
    {
        "catchPackets" or "setBackgroundValues" => Json.Convert(null, type),
        "setGameObject" when args is ["stage.frameRate", _] => Json.Convert(null, type),
        "isTrue" => Json.Convert(JsonValue.Create(Json.Text(game.Send(Request.FromFlash("getGameObject", args))) == "true"), type),
        ['l', 'n', 'k', ..] => Json.Convert(JsonValue.Create(Link(function, args)), type),
        "canUseSkill" when args.Length == 1 => Json.Convert(game.Send(Request.CombatCanUseSkill(Integer(args[0]))), type),
        "useSkill" => Json.Convert(game.Send(Request.CombatUseSkill(Integer(args[0]))), type),
        "skillCooldownRemaining" => Json.Convert(JsonValue.Create(
            (int)(game.Send(Request.CombatSkillCooldown(Integer(args[0])))?.GetValue<double>() ?? 0)), type),
        "jumpCorrectRoom" => Move(Request.SkuaJump((string)args[0], (string)args[1],
            args.Length < 3 || (bool)args[2], args.Length >= 4 && (bool)args[3]), type),
        "walkTo" => Move(Request.Walk(Integer(args[0]), Integer(args[1]), Integer(args[2])), type),
        _ => Json.Convert(game.Send(Request.FromFlash(function, args)), type),
    };

    public IFlashObject<T> CreateFlashObject<T>(string path) => new FlashObject<T>(Open(path), this);

    private object? Link(string function, object[] args)
    {
        string Path(int arg) => links.TryGetValue(Convert.ToInt32(args[arg]), out var path)
            ? path
            : throw new InvalidOperationException($"Flash object {args[arg]} was already destroyed.");
        switch (function)
        {
            case "lnkCreate":
                return Open((string)args[0]);
            case "lnkGetChild":
            case "lnkGetArray":
                return Open($"{Path(0)}.{args[1]}");
            case "lnkGetValue":
                return ((IFlashUtil)this).GetGameObject(Path(0));
            case "lnkSetValue":
                ((IFlashUtil)this).SetGameObject(Path(0), args[1]);
                return null;
            case "lnkSetArray":
                ((IFlashUtil)this).SetGameObject($"{Path(0)}.{args[1]}", args[2]);
                return null;
            case "lnkCall":
                return ((IFlashUtil)this).CallGameFunction(Path(0), args[1..]);
            case "lnkDestroy":
                links.TryRemove(Convert.ToInt32(args[0]), out _);
                return null;
            default:
                throw new NotSupportedException($"Mira doesn't support Bot.Flash.Call(\"{function}\") yet.");
        }
    }

    private int Open(string path)
    {
        var id = Interlocked.Increment(ref lastLink);
        links[id] = path;
        return id;
    }

    private object? Move(Request request, Type type)
    {
        game.Send(request);
        return Json.Convert(null, type);
    }

    private static int Integer(object value)
    {
        if (value is int number)
            return number;
        try
        {
            return Json.Node(value)?.Deserialize<int>() ?? throw new MiraException("Expected an integer.");
        }
        catch (JsonException)
        {
            throw new MiraException("Expected an integer.");
        }
    }

    public object FromFlashXml(XElement el) => throw Unsupported.Member("Flash.FromFlashXml");

    public void Dispose() { }
}
