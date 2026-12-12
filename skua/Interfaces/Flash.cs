using System.Xml.Linq;
using Newtonsoft.Json;

namespace Skua.Core.Interfaces;

public interface IFlashObject<T> : IDisposable
{
    int ID { get; }
    IFlashUtil FlashUtil { get; init; }
    T? Value { get; set; }
    IFlashArray<T> ToArray();
    IFlashObject<R> GetChild<R>(string path);
    void ClearChild(string path);
}

public interface IFlashArray<T>
{
    IFlashObject<T> Get(int index);
    void Set(int index, T value);
}

public delegate void FlashCallHandler(string function, params object[] args);

public interface IFlashUtil : IDisposable
{
    event FlashCallHandler? FlashCall;
    void InitializeFlash();
    object FromFlashXml(XElement el);
    IFlashObject<T> CreateFlashObject<T>(string path);
    string? Call(string function, params object[] args);
    T? Call<T>(string function, params object[] args);
    object? Call(string function, Type type, params object[] args);

    bool IsWorldLoaded => !IsNull("world");
    bool IsNull(string path) => Call<bool>("isNull", path);

    string? GetGameObject(string path)
    {
        var (parent, key) = Address(path);
        return key is null ? Call("getGameObject", parent) : Call("getGameObjectKey", parent, key);
    }

    void SetGameObject(string path, object value)
    {
        var (parent, key) = Address(path);
        if (key is null)
            Call("setGameObject", parent, value);
        else
            Call("setGameObjectKey", parent, key, value);
    }

    string? GetGameObjectStatic(string path) => Call("getGameObjectS", path);
    string? GetArrayObject(string path, int index) => Call("getArrayObject", path, index);

    string? CallGameFunction(string path, params object[] args) =>
        args.Length == 0 ? Call("callGameFunction0", path) : Call("callGameFunction", [path, .. args]);

    T? GetGameObject<T>(string path, T? def = default) =>
        Read(path, def, static (flash, name) => flash.GetGameObject(name)) ?? def;

    T? GetGameObjectStatic<T>(string path, T? def = default) =>
        Read(path, def, static (flash, name) => flash.GetGameObjectStatic(name));

    T? GetArrayObject<T>(string path, int index, T? def = default) =>
        Read((path, index), def, static (flash, row) => flash.GetArrayObject(row.path, row.index));

    T? CallGameFunction<T>(string path, params object[] args) =>
        Read((path, args), default(T), static (flash, call) => flash.CallGameFunction(call.path, call.args));

    List<T> SelectArrayObjects<T>(string path, string selector)
    {
        try
        {
            var json = Call("selectArrayObjects", path, selector);
            return JsonConvert.DeserializeObject<List<T>>(json!)!;
        }
        catch
        {
            return [];
        }
    }

    private T? Read<T, TInput>(TInput input, T? fallback, Func<IFlashUtil, TInput, string?> request)
    {
        try
        {
            return JsonConvert.DeserializeObject<T>(request(this, input)!);
        }
        catch
        {
            return fallback;
        }
    }

    private static (string Parent, string? Key) Address(string path)
    {
        var bracket = path.IndexOf('[');
        if (bracket < 0)
            return (path, null);

        var trimmed = path.AsSpan().TrimEnd("[]\"");
        if (trimmed.IsEmpty)
            throw new InvalidOperationException("Missing Flash object key.");
        var start = trimmed.LastIndexOfAny('[', ']', '"') + 1;
        return (path[..bracket], trimmed[start..].ToString());
    }
}
