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
    public async Task Protocol_v1_carries_options_requests_events_and_outcomes()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-v1-");
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var entry = Path.Combine(scripts, "Trip.cs");
            JsonObject Compile()
            {
                using var output = new StringWriter();
                Compiler.Run(scripts, Path.Combine(root.FullName, "cache"), "Trip.cs", output);
                return JsonNode.Parse(output.ToString())!.AsObject();
            }

            File.WriteAllText(entry, "public class Trip { public void ScriptMain(IScriptInterface bot) { } }\n#error Missing name");
            Check(Frame("compileError"), Compile());

            File.WriteAllText(Path.Combine(scripts, "CoreFarms.cs"), "public class CoreFarms { public static string Title => \"Trip\"; }");
            File.WriteAllText(entry, """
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
                                var token = ((IScriptManager)bot.Manager).ScriptCts!.Token;
                                var callback = new System.Threading.Tasks.TaskCompletionSource<int>();
                                token.Register(() => callback.SetResult(Environment.CurrentManagedThreadId));
                                bot.Log("ready");
                                bot.Log(callback.Task.WaitAsync(TimeSpan.FromSeconds(5)).Result.ToString());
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
                [scripts] = "/Scripts",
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
        finally
        {
            root.Delete(recursive: true);
        }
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
        var reader = 0;
        var worker = Task.Run(() =>
        {
            reader = Environment.CurrentManagedThreadId;
            Worker.Listen((int)peer.Handle);
        }, TestContext.Current.CancellationToken);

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

        try
        {
            Check(Frame("ready"), Read());
            Send(start);
            Check(Frame("events"), Read());

            // Keep the first run waiting for its subscription while a second run fails or stops.
            var loud = start.DeepClone().AsObject();
            loud["run"] = 8;
            foreach (var note in new[] { "large request", "large log", "large error", "stop" })
            {
                loud["options"]!["Note"] = note;
                Send(loud);
                string? callback = null;
                JsonObject frame;
                while (true)
                {
                    frame = Read();
                    Assert.Equal(8, frame["run"]!.GetValue<long>());
                    if (frame["type"]!.ToString() == "ended")
                        break;
                    if (frame["type"]!.ToString() == "log")
                    {
                        if (frame["text"]!.ToString() == "ready")
                            Send(new JsonObject { ["type"] = "stop", ["run"] = 8 });
                        else
                            callback = frame["text"]!.ToString();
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
                    Assert.Equal("stopped", frame["outcome"]!["kind"]!.ToString());
                    Assert.NotNull(callback);
                    Assert.NotEqual(reader.ToString(), callback);
                    continue;
                }
                Assert.Equal("failed", frame["outcome"]!["kind"]!.ToString());
                var message = frame["outcome"]!["message"]!.ToString();
                Assert.Contains("16 MiB", message);
                if (note == "large error")
                    Assert.Contains("Missing item", message);
            }

            Send(Frame("subscribed"));
            var first = Read();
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
            client.Shutdown(SocketShutdown.Both);
            await worker.WaitAsync(TimeSpan.FromSeconds(10), TestContext.Current.CancellationToken);
        }
    }
}
