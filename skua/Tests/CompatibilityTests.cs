using System.Text.Json;

namespace Mira.Skua.Tests;

public class CompatibilityTests(ITestOutputHelper output)
{
    [Fact(Explicit = true)]
    public void Check_collection()
    {
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        var scripts = Path.Combine(Environment.GetEnvironmentVariable("MIRA_SKUA_TEST_HOME")
            ?? Path.Combine(home, "Mira", "skua"), "Scripts");
        var report = Compatibility.Check(scripts, output);
        var folder = Directory.CreateDirectory(Path.Combine(home, ".local", "state", "mira", "skua"));
        var path = Path.Combine(folder.FullName, $"{DateTime.UtcNow:yyyyMMdd-HHmmss}-{Environment.ProcessId}.json");
        var json = JsonSerializer.SerializeToUtf8Bytes(report, new JsonSerializerOptions { WriteIndented = true });
        using (var file = new FileStream(path, FileMode.CreateNew))
            file.Write(json);
        output.WriteLine($"{report.Compiled}/{report.Listed} compiled. {report.Failed} failed. Report at {path}");
        Assert.NotEqual(0, report.Compiled);

        if (Environment.GetEnvironmentVariable("MIRA_SKUA_BASELINE") is not { } baseline)
            return;
        using var previous = JsonDocument.Parse(File.ReadAllBytes(baseline));
        Assert.Equal(previous.RootElement.GetProperty("Fingerprint").GetString(), report.Fingerprint);
        var before = previous.RootElement.GetProperty("Entries").Deserialize<Dictionary<string, Compatibility.Result>>()!;
        Assert.Equal(before.Keys, report.Entries.Keys);
        var regressions = new List<string>();
        foreach (var (name, result) in report.Entries)
        {
            var old = before[name];
            if (old.Class != result.Class || old.Error != result.Error)
            {
                output.WriteLine($"{name} changed from {old.Error ?? old.Class} to {result.Error ?? result.Class}");
                if (old.Error is null)
                    regressions.Add(name);
            }
            else if (!old.Diagnostics.SequenceEqual(result.Diagnostics))
                output.WriteLine($"{name} has different diagnostics.");
        }
        Assert.Empty(regressions);
    }

    [Fact]
    public void Inventory_records_omitted_defaults_for_the_bound_types()
    {
        var usage = Inspect("""
            bot.Flash.GetGameObject<bool>("enabled");
            bot.Flash.GetGameObject<int>("count");
            bot.Flash.GetGameObject<string>("label");
            bot.Flash.GetGameObject<DateTime>("time");
            void Read<T>() => bot.Flash.GetGameObject<T>("value");
            bot.Map.ClearMapItemsCache();
            new Option<bool>("Keep", "Keep", "");
            """);

        string Default(string method) =>
            Assert.Single(Assert.Single(usage.Members, item => item.Key.Contains(method)).Value.Defaults);
        Assert.Equal("def=false", Default(".GetGameObject<bool>("));
        Assert.Equal("def=0", Default(".GetGameObject<int>("));
        Assert.Equal("def=null", Default(".GetGameObject<string>("));
        Assert.Equal("def=default(System.DateTime)", Default(".GetGameObject<System.DateTime>("));
        Assert.Equal("def=default(T?)", Default(".GetGameObject<T>("));
        Assert.Equal("specificMap=null", Default(".ClearMapItemsCache("));
        var option = Assert.Single(usage.Members, item => item.Key.Contains("Option<bool>.Option("));
        Assert.Equal(["defaultValue=false", "transient=false"], option.Value.Defaults);
    }

    [Fact]
    public void Inventory_counts_dynamic_arguments_and_conditional_indexers_once()
    {
        var usage = Inspect("""
            dynamic d = bot;
            d.Consume(d.Inner);
            _ = d?[3];
            """);

        Assert.Equal(["Consume(1)", "Inner", "[]"], usage.Dynamic.Select(item => item.Split(' ')[0]));
    }

    [Fact]
    public void Inventory_combines_extension_and_static_calls_with_the_same_inferred_type()
    {
        var usage = Inspect("""
            int[] items = [1, 2];
            items.Swap(indexA: 0, 1);
            EnumerableExtensions.Swap(items, 0, indexB: 1);
            """);

        var swap = Assert.Single(usage.Members, item => item.Key.Contains(".Swap"));
        Assert.StartsWith("Skua.Core.Utils.EnumerableExtensions.Swap<int>(", swap.Key);
        Assert.Equal("System.Collections.Generic.IList<int>", swap.Value.Type);
        Assert.Equal(["indexA", "indexB"], swap.Value.Named);
    }

    private static ApiUsage Inspect(string body)
    {
        var cache = Directory.CreateTempSubdirectory();
        try
        {
            var usage = new ApiUsage();
            var snapshot = new Dictionary<string, string>
            {
                ["Probe.cs"] = $$"""
                    public class Probe
                    {
                        public void ScriptMain(IScriptInterface bot)
                        {
                            {{body}}
                        }
                    }
                    """,
            };
            new Compiler(cache.FullName, cache.FullName, snapshot, usage.Inspect).CompileOnly("Probe.cs");
            return usage;
        }
        finally
        {
            cache.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_nested_scripts_root_cannot_compile_against_the_outer_helpers()
    {
        var root = Directory.CreateTempSubdirectory();
        try
        {
            root.CreateSubdirectory("Nested/Sub");
            void Write(string path, string text) => File.WriteAllText(Path.Combine(root.FullName, path), text);
            Write("scripts.json", """
                [{"path":"Outer.cs","name":"Outer"}, {"path":"Nested/Sub/Inner.cs","name":"Inner"}]
                """);
            Write("CoreBots.cs", "");
            Write("Nested/CoreBots.cs", "");
            Write("Helper.cs", "public class Helper { }");
            const string script = """
                //cs_include Scripts/Helper.cs
                public class Probe : Helper { public void ScriptMain(IScriptInterface bot) { } }
                """;
            Write("Outer.cs", script);
            Write("Nested/Sub/Inner.cs", script);

            var report = Compatibility.Check(root.FullName, output);

            Assert.Equal("Probe", report.Entries["Outer.cs"].Class);
            Assert.Contains("Nested/CoreBots.cs", report.Entries["Nested/Sub/Inner.cs"].Error);
            Assert.DoesNotContain("Nested/Sub/Inner.cs", report.Usage.Sources);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Checking_a_collection_compiles_the_helpers_and_never_runs_script_code()
    {
        var root = Directory.CreateTempSubdirectory();
        try
        {
            var marker = Path.Combine(root.FullName, "executed");
            void Write(string path, string text) => File.WriteAllText(Path.Combine(root.FullName, path), text);
            Write("scripts.json", """
                [{"path":"Guard.cs","name":"Check"}, {"path":"CoreFarms.cs","name":" null "},
                 {"path":"Bad.cs","name":"Bad"}, {"path":"Missing.cs","name":"Missing"},
                 {"path":"Shared.cs","name":"Shared"}]
                """);
            Write("CoreFarms.cs", """
                public class Farm
                {
                    public static void Jump(IScriptInterface bot) => bot.Map.Jump("Gate", "Left", clientOnly: true);
                }
                """);
            Write("Shared.cs", """
                //cs_include Scripts/CoreFarms.cs
                //cs_include Guard.cs
                public class Shared : Farm { }
                """);
            Write("Guard.cs", $$"""
                //cs_include Scripts/shared.cs
                public class Guard
                {
                    [ModuleInitializer]
                    public static void Initialize() => Touch();
                    public Guard() => Touch();
                    public void ScriptMain(IScriptInterface bot)
                    {
                        Touch();
                        Shared.Jump(bot);
                        bot.Flash.Call("probe");
                        dynamic value = bot;
                        value.Foo();
                    }
                    private static void Touch() => File.AppendAllText(@"{{marker}}", "called");
                }
                """);
            Write("Bad.cs", "public class Broken { public void ScriptMain(IScriptInterface bot) { Unknown(); } }");
            Write("Missing.cs", "//cs_include Scripts/Absent.cs");

            var check = Compatibility.Check(root.FullName, output);

            Assert.False(File.Exists(marker));
            Assert.Equal(1, check.Compiled);
            Assert.Equal(3, check.Failed);
            Assert.Equal("Guard", check.Entries["Guard.cs"].Class);
            Assert.Contains("CS0103", Assert.Single(check.Entries["Bad.cs"].Diagnostics));
            Assert.Contains("Absent.cs", check.Entries["Missing.cs"].Error);
            Assert.Contains("ScriptMain", check.Entries["Shared.cs"].Error);
            var jump = Assert.Single(check.Usage.Members, item => item.Key.Contains(".Jump(")).Value;
            Assert.Contains("clientOnly", jump.Named);
            Assert.Contains("autoCorrect=true", jump.Defaults);
            Assert.Contains(check.Usage.Dynamic, item => item.StartsWith("Foo("));
            Assert.Contains(check.Usage.Flash, item => item.StartsWith("Call probe"));

            Compiler.Compile(root.FullName, Path.Combine(root.FullName, "cache"), "Guard.cs");
            Assert.True(File.Exists(marker));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }
}
