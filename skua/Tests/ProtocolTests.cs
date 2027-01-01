using System.Buffers.Binary;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Mira.Skua.Tests;

public class ProtocolTests
{
    private readonly JsonNode fixtures = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Fixtures", "protocol-v1.json")))!;

    private JsonObject Frame(string name, long? id = null)
    {
        var frame = fixtures[name]!.DeepClone().AsObject();
        if (id.HasValue)
            frame["id"] = id.Value;
        return frame;
    }

    private static void Check(JsonNode expected, JsonNode actual) =>
        Assert.True(JsonNode.DeepEquals(expected, actual), $"Expected {expected}, received {actual}");

    [Fact]
    public void Replies_reuse_only_returned_buffers_within_the_limit()
    {
        var replies = new Protocol.ReplyBuffer();
        var inventory = replies.Copy(new byte[8192]);
        replies.Return(inventory);
        var first = replies.Copy("1"u8);
        Assert.Same(inventory.Array, first.Array);
        Assert.NotSame(first.Array, replies.Copy("2"u8).Array);
        Assert.Equal("1"u8, first.AsSpan());

        var huge = replies.Copy(new byte[(256 << 10) + 1]);
        replies.Return(huge);
        Assert.NotSame(huge.Array, replies.Copy("3"u8).Array);
    }

    [Fact]
    public async Task Protocol_v1_carries_options_requests_events_and_outcomes()
    {
        using var home = new ScriptHome();
        var entry = Path.Combine(home.Scripts, "Trip.cs");
        JsonObject Compile()
        {
            using var output = new StringWriter();
            Compiler.Run(home.Scripts, home.Cache, "Trip.cs", output);
            return JsonNode.Parse(output.ToString())!.AsObject();
        }

        home.Write("Trip.cs", "public class Trip { public void ScriptMain(IScriptInterface bot) { } }\n#error Missing name");
        Check(Frame("compileError"), Compile());

        home.Write("CoreFarms.cs", "public class CoreFarms { public static string Title => \"Trip\"; }");
        home.Write("Trip.cs", """
            //cs_include CoreFarms.cs
            public class Trip
            {
                public enum Route { First_Stop, Last_Stop }
                public List<IOption> Options = [
                    new Option<int>("Count", "Visits", "Number of visits", 2),
                    new Option<string>("Note", "", ""),
                    new Option<bool>("Enabled", "", ""),
                    new Option<double>("Delay", "", "", 0.5)
                ];
                public string[] MultiOptions = ["Return_Trip"];
                public List<IOption> Return_Trip = [new Option<Route>("Start", "Start at", "", Route.First_Stop)];

                public void ScriptMain(IScriptInterface bot)
                {
                    switch (bot.Config.Get<string>("Note"))
                    {
                        case "stop":
                            var (replied, warned, script) = ((ManualResetEventSlim, ManualResetEventSlim, WeakReference))
                                AppContext.GetData(bot.Manager.CompiledScript);
                            script.Target = System.Runtime.Loader.AssemblyLoadContext.GetLoadContext(GetType().Assembly);
                            var token = ((IScriptManager)bot.Manager).ScriptCts!.Token;
                            token.Register(() =>
                            {
                                bot.Log("stopping");
                                if (!replied.Wait(TimeSpan.FromSeconds(5)))
                                    throw new TimeoutException("The other script never got its reply.");
                                throw new InvalidOperationException("Stop callback failed.");
                            });
                            bot.Log("ready");
                            warned.Wait(TimeSpan.FromSeconds(10));
                            return;
                        case "large request": bot.ShowMessageBox(new string('x', 16 << 20), "Trip", true); break;
                        case "large log": bot.Log(new string('x', 16 << 20)); break;
                        case "large error": throw new Exception("Missing item: " + new string('x', 16 << 20));
                    }
                    string map = "";
                    int quest = 0;
                    bot.Events.MapChanged += value => map = value;
                    bot.Events.QuestAccepted += id => quest = id;
                    if (bot.ShowMessageBox("Continue?", CoreFarms.Title, true) != true)
                        throw new Exception("Declined");
                    if (bot.Inventory.Items.Count != 1)
                        throw new Exception("Missing inventory item");
                    var c = bot.Config;
                    var route = c.Get<Route>(Return_Trip[0]);
                    var inputs = FormattableString.Invariant($"{c.Get<int>("Count")} {c.Get<string>("Note")} {route} {c.Get<bool>("Enabled")} {c.Get<double>("Delay")}");
                    bot.Log($"{bot.Manager.LoadedScript} {inputs} {map} {quest} {bot.Player.Cell}");
                }
            }
            """);
        var result = Compile();
        Assert.True(result["error"] is null, result.ToJsonString());
        var compiled = result["ok"]!.AsObject();
        var start = Frame("start");
        var resolvedEntry = compiled["sources"]![entry]!.GetValue<string>();
        var directories = new Dictionary<string, string>
        {
            [home.Scripts] = "/Scripts",
            [Path.GetDirectoryName(resolvedEntry)!] = "/Scripts",
        };
        foreach (var key in new[] { "assembly", "core" })
        {
            var path = compiled[key]!.GetValue<string>();
            directories.Add(Path.GetDirectoryName(path)!, "/cache/" + key);
            compiled[key] = Normalize(path);
            start[key] = path;
        }

        string Normalize(string path) => Path.Combine(directories[Path.GetDirectoryName(path)!], Path.GetFileName(path));

        foreach (var key in new[] { "sources", "sourceHashes", "outputs" })
        {
            var normalized = new JsonObject();
            foreach (var (path, value) in compiled[key]!.AsObject())
            {
                if (key == "sources")
                    normalized.Add(Normalize(path), value is null ? null : Normalize(value.GetValue<string>()));
                else
                {
                    var digest = Convert.ToHexStringLower(SHA256.HashData(File.ReadAllBytes(path)));
                    Assert.Equal(digest, value!.GetValue<string>());
                    normalized.Add(Normalize(path), "sha256");
                }
            }
            compiled[key] = normalized;
        }
        Check(Frame("compiled"), result);
        await Exercise(start);
    }

    private async Task Exercise(JsonObject start)
    {
        using var listener = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        listener.Bind(new UnixDomainSocketEndPoint($"/tmp/mira-{Guid.NewGuid():N}"));
        listener.Listen(1);
        using var client = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        client.Connect(listener.LocalEndPoint!);
        using var peer = listener.Accept();
        using var stream = new NetworkStream(client) { ReadTimeout = 10000, WriteTimeout = 10000 };
        var worker = Task.Run(() => Worker.Listen((int)peer.Handle), TestContext.Current.CancellationToken);

        void Send(JsonObject frame)
        {
            byte[] body = JsonSerializer.SerializeToUtf8Bytes(frame);
            Span<byte> length = stackalloc byte[4];
            BinaryPrimitives.WriteInt32BigEndian(length, body.Length);
            stream.Write(length);
            stream.Write(body);
        }

        JsonObject Read()
        {
            Span<byte> length = stackalloc byte[4];
            stream.ReadExactly(length);
            int size = BinaryPrimitives.ReadInt32BigEndian(length);
            Assert.InRange(size, 1, 16 << 20);
            byte[] body = new byte[size];
            stream.ReadExactly(body);
            return JsonNode.Parse(body)!.AsObject();
        }

        long Expect(string name, JsonObject frame)
        {
            long id = frame["id"]!.GetValue<long>();
            Check(Frame(name, id), frame);
            return id;
        }

        using var replied = new ManualResetEventSlim();
        using var warned = new ManualResetEventSlim();
        var assembly = start["assembly"]!.ToString();
        var script = new WeakReference(null);
        AppContext.SetData(assembly, (replied, warned, script));
        try
        {
            Check(Frame("ready"), Read());
            Send(start);
            Check(Frame("events"), Read());

            // Keep the first run waiting for its subscription while a second run fails or stops.
            var loud = start.DeepClone().AsObject();
            loud["run"] = 8;
            JsonObject? first = null;
            foreach (var note in new[] { "large request", "large log", "large error", "stop" })
            {
                loud["options"]!["Note"] = note;
                Send(loud);
                JsonObject frame;
                while (true)
                {
                    frame = Read();
                    if (frame["run"]!.GetValue<long>() == 7)
                    {
                        Assert.Equal("stop", note);
                        Assert.Equal("call", frame["type"]!.ToString());
                        first = frame;
                        replied.Set();
                        continue;
                    }
                    Assert.Equal(8, frame["run"]!.GetValue<long>());
                    if (frame["type"]!.ToString() == "ended")
                        break;
                    if (frame["type"]!.ToString() == "log")
                    {
                        var text = frame["text"]!.ToString();
                        if (text == "ready")
                        {
                            Assert.True(script.IsAlive);
                            Send(new JsonObject { ["type"] = "stop", ["run"] = 8 });
                        }
                        else if (text == "stopping")
                            Send(Frame("subscribed"));
                        else
                        {
                            Assert.Equal("warn", frame["level"]!.ToString());
                            Assert.Contains("Stop callback failed.", text);
                            warned.Set();
                        }
                    }
                    if (frame["type"]!.ToString() == "call" && frame["request"]!["op"]!.ToString() != "next")
                    {
                        var reply = Frame("subscribed", frame["id"]!.GetValue<long>());
                        reply["run"] = 8;
                        Send(reply);
                    }
                }
                if (note == "stop")
                {
                    Assert.True(warned.IsSet);
                    Assert.Equal("stopped", frame["outcome"]!["kind"]!.ToString());
                    continue;
                }
                Assert.Equal("failed", frame["outcome"]!["kind"]!.ToString());
                var message = frame["outcome"]!["message"]!.ToString();
                Assert.Contains("16 MiB", message);
                if (note == "large error")
                    Assert.Contains("Missing item", message);
            }

            for (var i = 0; script.IsAlive && i < 200; i++)
                await Task.Delay(50, TestContext.Current.CancellationToken);
            Assert.False(script.IsAlive, "The worker kept an ended script loaded while another was running.");

            Assert.NotNull(first);
            while (first["request"]?["domain"]?.ToString() is "dropRegistry" or "questRegistry" or "boostRegistry")
            {
                Send(Frame("subscribed", first["id"]!.GetValue<long>()));
                first = Read();
            }
            var second = Read();
            var (ask, next) = first["type"]!.ToString() == "ask" ? (first, second) : (second, first);
            long dialog = Expect("ask", ask);
            Send(Frame("notifications", Expect("next", next)));
            Send(Frame("lagged", Expect("next", Read())));
            Check(Frame("warning"), Read());
            long waiting = Expect("next", Read());
            Send(Frame("answer", dialog));
            var inventory = Read();
            Assert.Equal("world.myAvatar.items", inventory["request"]!["args"]![0]!.ToString());
            var items = Frame("reply", inventory["id"]!.GetValue<long>());
            items["ok"] = JsonSerializer.Serialize(new[] { new { ItemID = 1, sDesc = new string('x', 8192) } });
            Send(items);
            Send(Frame("reply", Expect("call", Read())));
            Check(Frame("log"), Read());
            Check(Frame("cancel", waiting), Read());
            Check(Frame("completed"), Read());

            Send(start);
            long subscription = Expect("events", Read());
            Send(Frame("stop"));
            Check(Frame("cancel", subscription), Read());
            Check(Frame("stopped"), Read());

            Send(start);
            Send(Frame("error", Expect("events", Read())));
            var failed = Read();
            var expected = Frame("failed");
            Assert.False(string.IsNullOrEmpty(failed["outcome"]?["stack"]?.GetValue<string>()));
            expected["outcome"]!["stack"] = failed["outcome"]!["stack"]!.DeepClone();
            Check(expected, failed);
        }
        finally
        {
            AppContext.SetData(assembly, null);
            replied.Set();
            warned.Set();
            client.Shutdown(SocketShutdown.Both);
            await worker.WaitAsync(TimeSpan.FromSeconds(10), TestContext.Current.CancellationToken);
        }
    }
}
