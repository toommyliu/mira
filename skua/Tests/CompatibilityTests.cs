using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;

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
        var previous = JsonSerializer.Deserialize<Compatibility>(File.ReadAllBytes(baseline))!;
        var (regressions, notes) = report.Compare(previous);
        foreach (var change in notes.Concat(regressions))
            output.WriteLine(change);
        Assert.Empty(regressions);
    }

    [Theory]
    [InlineData("int")]
    [InlineData("int?")]
    public void An_omitted_timeout_must_keep_its_bound_value_even_when_both_scripts_compile(string type)
    {
        var before = WaitReport($"bool ForDrop(string name, {type} timeout = 10);");
        var baseline = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(before))!;
        Assert.Empty(before.Compare(baseline).Regressions);

        var after = WaitReport($"bool ForDrop(string name, {type} timeout = 5);");
        var regression = Assert.Single(after.Compare(baseline).Regressions);
        Assert.Contains($"IScriptWait.ForDrop(string, {type})", regression);
        Assert.Contains("timeout=10", regression);
        Assert.Contains("timeout=5", regression);
    }

    [Fact]
    public void A_default_that_no_call_uses_can_change()
    {
        const string calls = """wait.ForDrop("item", 30);""";
        var before = WaitReport("bool ForDrop(string name, int timeout = 10);", calls: calls);
        var after = WaitReport("bool ForDrop(string name, int timeout = 5);", calls: calls);

        Assert.Empty(after.Compare(before).Regressions);
    }

    [Fact]
    public void Comparison_requires_the_same_snapshot_entries_and_previously_compiling_classes()
    {
        var before = new Compatibility(null, "original", 1, 1, [])
        {
            Entries = { ["Probe.cs"] = new("Probe", null, []) },
        };
        var after = before with { Entries = [] };
        Assert.NotEmpty(after.Compare(before).Regressions);
        Assert.NotEmpty(before.Compare(before with { Fingerprint = "edited" }).Regressions);

        after.Entries["Probe.cs"] = new("Other", null, []);
        Assert.NotEmpty(after.Compare(before).Regressions);
        after.Entries["Probe.cs"] = new(null, "failed", []);
        Assert.NotEmpty(after.Compare(before).Regressions);
        Assert.Empty(before.Compare(after).Regressions);
    }

    [Fact]
    public void A_different_overload_or_return_type_is_a_regression()
    {
        var before = WaitReport("bool ForDrop(string name);");
        var overload = WaitReport("bool ForDrop(object name);");
        var (regressions, notes) = overload.Compare(before);
        Assert.Contains("ForDrop(string)", Assert.Single(regressions));
        Assert.Contains("ForDrop(object)", Assert.Single(notes));

        var changed = WaitReport("int ForDrop(string name);");
        var difference = Assert.Single(changed.Compare(before).Regressions);
        Assert.Contains("bool", difference);
        Assert.Contains("int", difference);
    }

    [Fact]
    public void An_added_overload_cannot_take_over_a_call_even_if_the_original_is_still_used()
    {
        const string calls = """wait.ForDrop("first"); wait.ForDrop((object)"second");""";
        var before = WaitReport("bool ForDrop(object item);", calls: calls);
        var after = WaitReport("bool ForDrop(object item); bool ForDrop(string item);", calls: calls);

        var (regressions, notes) = after.Compare(before);
        Assert.Contains("ForDrop(object)", Assert.Single(regressions));
        Assert.Contains("ForDrop(string)", Assert.Single(notes));
    }

    [Fact]
    public void Assembly_and_runtime_changes_are_informational_for_the_same_source_contract()
    {
        const string method = "bool ForDrop(string name);";
        var before = WaitReport(method) with { Runtime = "older" };
        var after = WaitReport(method, "Mira.Skua.Bot");
        var (regressions, notes) = after.Compare(before);

        Assert.Empty(regressions);
        Assert.Contains(notes, note => note.Contains("older"));
        Assert.Contains(notes, note => note.Contains("Skua.Core.Interfaces"));
        Assert.Contains(notes, note => note.Contains("Mira.Skua.Bot"));
    }

    private static Compatibility WaitReport(string method, string assembly = "Skua.Core.Interfaces",
        string calls = """wait.ForDrop("item");""")
    {
        var runtime = MetadataReference.CreateFromFile(typeof(object).Assembly.Location);
        var library = new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary);
        var api = CSharpCompilation.Create(assembly, [CSharpSyntaxTree.ParseText($$"""
            namespace Skua.Core.Interfaces;
            public interface IScriptWait { {{method}} }
            """)], [runtime], library);
        var script = CSharpSyntaxTree.ParseText($$"""
            using Skua.Core.Interfaces;
            public class Probe { public void ScriptMain(IScriptWait wait) { {{calls}} } }
            """, path: "Probe.cs");
        var compilation = CSharpCompilation.Create("Entry", [script], [runtime, api.ToMetadataReference()], library);
        Assert.DoesNotContain(compilation.GetDiagnostics(), d => d.Severity == DiagnosticSeverity.Error);
        var report = new Compatibility(null, "same inputs", 1, 1, [])
        {
            Entries = { ["Probe.cs"] = new("Probe", null, []) },
            Assemblies = { [assembly] = "hash" },
        };
        report.Usage.Inspect(compilation);
        return report;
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
    public void Inventory_ignores_runner_fault_handlers_but_keeps_script_calls()
    {
        var usage = Inspect("""
            async void Run() { await Task.Yield(); bot.Wait.ForDrop("item"); }
            new Thread(Run).Start();
            """);

        Assert.DoesNotContain(usage.Members.Keys, key => key.Contains("Mira.Skua.Bot.Faults"));
        Assert.Contains(usage.Members.Keys, key => key.Contains("IScriptWait.ForDrop("));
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
    public void Absolute_includes_must_resolve_inside_the_snapshot()
    {
        var root = Directory.CreateTempSubdirectory();
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var outside = Path.Combine(root.FullName, "Other.cs");
            var inside = Path.Combine(scripts, "Helper.cs");
            File.WriteAllText(outside, "public class Other { }");
            File.WriteAllText(inside, "public class Helper { }");
            File.WriteAllText(Path.Combine(scripts, "scripts.json"), """
                [{"path":"Inside.cs","name":"Inside"}, {"path":"Outside.cs","name":"Outside"}]
                """);
            File.WriteAllText(Path.Combine(scripts, "Inside.cs"), $$"""
                //cs_include {{inside}}
                public class Inside : Helper { public void ScriptMain(IScriptInterface bot) { } }
                """);
            File.WriteAllText(Path.Combine(scripts, "Outside.cs"), $$"""
                //cs_include {{outside}}
                public class Outside : Other { public void ScriptMain(IScriptInterface bot) { } }
                """);

            var report = Compatibility.Check(scripts, output);

            Assert.Equal("Inside", report.Entries["Inside.cs"].Class);
            Assert.Contains("outside the snapshot", report.Entries["Outside.cs"].Error);
            Assert.DoesNotContain(outside, report.Usage.Sources);
        }
        finally
        {
            root.Delete(recursive: true);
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
