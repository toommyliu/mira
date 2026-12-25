using System.Collections;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Flash;
using Skua.Core.Interfaces;

namespace Mira.Skua.Tests;

public class FlashTests
{
    private record Tag([property: JsonProperty("sLabel")] string Name);

    private sealed class ForwardingFlash(IFlashUtil inner) : IFlashUtil
    {
        public List<string> Calls { get; } = [];

        public T? Call<T>(string function, params object[] args)
        {
            Calls.Add(function);
            return inner.Call<T>(function, args);
        }

        public string? Call(string function, params object[] args)
        {
            Calls.Add(function);
            return inner.Call(function, args);
        }

        public event FlashCallHandler? FlashCall
        {
            add => inner.FlashCall += value;
            remove => inner.FlashCall -= value;
        }

        public IFlashObject<T> CreateFlashObject<T>(string path) => inner.CreateFlashObject<T>(path);
        public object? Call(string function, Type type, params object[] args) => inner.Call(function, type, args);
        public object FromFlashXml(System.Xml.Linq.XElement el) => inner.FromFlashXml(el);
        public void InitializeFlash() => inner.InitializeFlash();
        public void Dispose() => inner.Dispose();
    }

    [Fact]
    public void Dynamic_movement_uses_native_guards_once_and_keeps_the_void_result()
    {
        var game = new Offline((_, _) => true);
        var flash = game.Bot().Flash;

        Assert.Null(flash.Call("jumpCorrectRoom", "r2", "Left"));
        Assert.Null(flash.Call("jumpCorrectRoom", "r3", "Right", false, true));
        Assert.Null(flash.Call("walkTo", 11, 22, 8));
        Assert.Null(flash.Call("walkTo", 33, 44, 12));

        Assert.Equal([
            """{"domain":"skua","op":"jump","cell":"r2","pad":"Left","autoCorrect":true,"clientOnly":false}""",
            """{"domain":"skua","op":"jump","cell":"r3","pad":"Right","autoCorrect":false,"clientOnly":true}""",
            """{"domain":"player","op":"walkTo","x":11,"y":22}""",
            """{"domain":"player","op":"walkTo","x":33,"y":44,"speed":12}""",
        ], game.Calls.Select(call => call.ToJsonString()));
    }

    [Fact]
    public void Only_supported_callbacks_cross_the_dynamic_flash_boundary()
    {
        var game = new Offline((_, _) => "42");
        var flash = game.Bot().Flash;

        Assert.Throws<MiraException>(() => flash.Call("setServerPacketLines", true));
        Assert.Throws<MiraException>(() => flash.Call("skua.jumpCorrectRoom", "r2", "Left"));
        Assert.Equal(42, flash.Call<int>("getGameObject", "world.score"));
        Check(Assert.Single(game.Calls), "getGameObject", ["world.score"]);
    }

    [Fact]
    public void Creating_a_handle_keeps_callbacks_on_the_scripts_flash_wrapper()
    {
        var game = new Offline((_, _) => 42);
        var flash = game.Bot().Flash;
        using var wrapper = new ForwardingFlash(flash);
        using var root = new FlashObject<int>(flash.Call<int>("lnkCreate", "world"), wrapper);

        using (var score = root.Create("score"))
        {
            Assert.Same(wrapper, score.FlashUtil);
            Assert.Equal(42, score.Value);
        }

        Assert.Equal(["lnkCreate", "lnkGetValue", "lnkDestroy"], wrapper.Calls);
        Check(Assert.Single(game.Calls), "getGameObject", ["score"]);
    }

    [Fact]
    public void A_child_keeps_its_own_path_after_the_parent_closes()
    {
        var game = new Offline((_, _) => """{"sLabel":"Amber"}""");
        var flash = game.Bot().Flash;
        var root = (FlashObject<object>)flash.CreateFlashObject<object>("world");
        using var child = root.GetChild<Tag>("tags[\"a.b\"]");
        root.Dispose();

        Assert.Same(flash, child.FlashUtil);
        Assert.Equal("Amber", child.Value?.Name);
        child.Value = null;
        using var other = root.Create("world.name");
        Assert.Throws<InvalidOperationException>(() => root.GetChild<string>("name"));
        Assert.Contains("lnkDeleteChild", Assert.Throws<NotSupportedException>(() => other.ClearChild("x")).Message);
        Assert.Contains("Flash.FromFlashXml", Assert.Throws<NotSupportedException>(() => flash.FromFlashXml(new("x"))).Message);
        Assert.Collection(game.Calls,
            read => Check(read, "getGameObjectKey", ["world.tags", "a.b"]),
            write => Check(write, "setGameObjectKey", ["world.tags", "a.b", null]));
    }

    [Fact]
    public void Array_views_share_the_root_and_release_items_as_the_live_array_shrinks()
    {
        var length = 3;
        var game = new Offline((key, _) => key == "flash.getGameObject:rows.length" ? length-- : 42);
        var flash = game.Bot().Flash;
        using var root = flash.CreateFlashObject<int>("rows");
        var rows = root.ToArray();
        using (var item = rows.Get(4))
            Assert.Equal(42, item.Value);
        rows.Set(4, 12);

        var array = (FlashArray<int>)rows;
        Assert.Equal(root.ID, array.ID);
        var seen = new List<int>();
        foreach (var row in array)
        {
            if (seen.Count > 0)
                Assert.Throws<InvalidOperationException>(() => flash.Call("lnkGetValue", seen[^1]));
            seen.Add(row.ID);
        }
        Assert.Equal(2, seen.Count);
        Assert.Throws<InvalidOperationException>(() => flash.Call("lnkGetValue", seen[^1]));
        array.Dispose();
        Assert.Throws<InvalidOperationException>(() => root.Value = 0);
        Assert.Collection(game.Calls,
            read => Check(read, "getGameObject", ["rows.4"]),
            write => Check(write, "setGameObject", ["rows.4", 12]),
            first => Check(first, "getGameObject", ["rows.length"]),
            second => Check(second, "getGameObject", ["rows.length"]),
            end => Check(end, "getGameObject", ["rows.length"]));
    }

    [Fact]
    public void Reset_releases_the_current_item_and_restarts_at_zero()
    {
        var game = new Offline((_, _) => 2);
        var flash = game.Bot().Flash;
        using var array = (FlashArray<int>)flash.CreateFlashObject<int>("rows").ToArray();
        var iterator = ((IEnumerable)array).GetEnumerator();
        using ((IDisposable)iterator)
        {
            Assert.True(iterator.MoveNext());
            var first = (FlashObject<int>)iterator.Current;
            iterator.Reset();
            Assert.Throws<InvalidOperationException>(() => first.Value = 1);
            Assert.True(iterator.MoveNext());
            ((FlashObject<int>)iterator.Current).Value = 9;
        }
        Assert.Collection(game.Calls,
            first => Check(first, "getGameObject", ["rows.length"]),
            reset => Check(reset, "getGameObject", ["rows.length"]),
            write => Check(write, "setGameObject", ["rows.0", 9]));
    }

    [Fact]
    public void Typed_calls_preserve_the_callback_arguments_and_read_script_models()
    {
        var game = new Offline((key, _) => key switch
        {
            "flash.isNull:world" => false,
            "flash.selectArrayObjects:rows" => """[{"sLabel":"Gold"}]""",
            _ => """{"sLabel":"Amber"}""",
        });
        var flash = game.Bot().Flash;

        Assert.True(flash.IsWorldLoaded);
        Assert.Equal("Amber", flash.GetGameObjectStatic<Tag>("current")?.Name);
        Assert.Equal("Amber", flash.GetArrayObject<Tag>("rows", 1)?.Name);
        Assert.Equal("Gold", Assert.Single(flash.SelectArrayObjects<Tag>("rows", "tag")).Name);
        Assert.Equal("Amber", flash.CallGameFunction<Tag>("lookup", 3, false)?.Name);
        Assert.Equal("Amber", flash.CallGameFunction<Tag>("latest")?.Name);
        Assert.Collection(game.Calls,
            world => Check(world, "isNull", ["world"]),
            current => Check(current, "getGameObjectS", ["current"]),
            row => Check(row, "getArrayObject", ["rows", 1]),
            tags => Check(tags, "selectArrayObjects", ["rows", "tag"]),
            lookup => Check(lookup, "callGameFunction", ["lookup", 3, false]),
            latest => Check(latest, "callGameFunction0", ["latest"]));
    }

    [Fact]
    public void Generic_reads_distinguish_json_null_from_a_failed_request()
    {
        var game = new Offline((key, _) => key switch
        {
            "flash.getGameObject:bad" => "invalid",
            "flash.getGameObject:missing" => throw new MiraException("Offline"),
            _ => "null",
        });
        var flash = game.Bot().Flash;
        Assert.Equal("fallback", flash.GetGameObject("name", def: "fallback"));
        Assert.Null(flash.GetGameObjectStatic("name", def: "fallback"));
        Assert.Null(flash.GetArrayObject("names", index: 0, def: "fallback"));
        Assert.Null(flash.SelectArrayObjects<string>("names", "name"));
        Assert.Equal(7, flash.GetGameObject("[]", 7));
        Assert.Equal(7, flash.GetGameObject("bad", 7));
        Assert.Equal(7, flash.GetGameObject("missing", 7));
        using var missing = flash.CreateFlashObject<int>("missing");
        Assert.Equal(0, missing.Value);
        Assert.Throws<MiraException>(() => flash.GetGameObject("missing"));
        Assert.Equal(8, game.Calls.Count);
    }

    [Fact]
    public void Cancellation_prevents_requests_but_still_allows_local_cleanup()
    {
        var game = new Offline();
        using var stop = new CancellationTokenSource();
        IFlashUtil flash = new Flash(new Game(game, stop.Token));
        using var item = flash.CreateFlashObject<int>("count");
        stop.Cancel();

        Assert.Equal(0, item.Value);
        Assert.Equal(-1, flash.GetGameObject("count", -1));
        Assert.Throws<OperationCanceledException>(() => item.Value = 2);
        Assert.Throws<OperationCanceledException>(() => flash.CallGameFunction("refresh"));
        item.Dispose();
        Assert.Throws<InvalidOperationException>(() => flash.Call("lnkGetValue", item.ID));
        Assert.Empty(game.Calls);
    }

    private static void Check(JsonObject request, string function, JsonArray args)
    {
        Assert.Equal($"flash.{function}", request["function"]?.ToString());
        Assert.Equal(args.ToJsonString(), request["args"]?.ToJsonString());
    }
}
