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

        if (Environment.GetEnvironmentVariable("MIRA_SKUA_BASELINE") is not { } baseline)
        {
            Assert.NotEqual(0, report.Compiled);
            return;
        }
        var previous = JsonSerializer.Deserialize<Compatibility>(File.ReadAllBytes(baseline))!;
        var (regressions, notes) = report.Compare(previous);
        foreach (var note in notes)
            output.WriteLine($"[note] {note}");
        foreach (var regression in regressions)
            output.WriteLine($"[regression] {regression}");
        Assert.Empty(regressions);
    }

    [Fact]
    public void A_broken_core_is_compiled_once_per_snapshot_and_fails_every_dependent_entry()
    {
        var cache = Directory.CreateTempSubdirectory();
        try
        {
            const string core = """
                public class CoreBots
                {
                    void AprilFools() { }
                    void UserSpecificMessages() { }
                    void CollectData() { }
                    void SkuaVersionCheckerAsync() { }
                    void AutoReport() { }
                }
                """;
            var snapshot = new Dictionary<string, string>
            {
                ["CoreBots.cs"] = core + "public class Fixture { public void Broken() => UnknownMethod(); }",
            };
            string[] entries = ["A.cs", "B.cs", "C.cs"];
            foreach (var entry in entries)
                snapshot[entry] = "//cs_include CoreBots.cs\npublic class Probe { public void ScriptMain(IScriptInterface bot) { } }";

            var builds = 0;
            var compiler = new Compiler(cache.FullName, cache.FullName, snapshot, compilation =>
            {
                if (compilation.AssemblyName == RunContext.Core)
                    builds++;
            });
            foreach (var entry in entries)
            {
                var failure = Assert.Throws<Compiler.Failure>(() => compiler.CompileOnly(entry));
                Assert.Equal("Couldn't compile the Skua core scripts.", failure.Message);
                Assert.Equal("CS0103", Assert.Single(failure.Diagnostics).Id);
            }
            Assert.Equal(1, builds);

            var repaired = new Dictionary<string, string>(snapshot) { ["CoreBots.cs"] = core };
            var fresh = new Compiler(cache.FullName, cache.FullName, repaired);
            Assert.Equal("Probe", fresh.CompileOnly(entries[0]).Entry.Class);
        }
        finally
        {
            cache.Delete(recursive: true);
        }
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
    public void Nonfinite_defaults_are_compared_by_value()
    {
        var before = WaitReport("bool ForDrop(string name, double timeout = double.NaN);");
        var after = WaitReport("bool ForDrop(string name, double timeout = double.PositiveInfinity);");
        var regression = Assert.Single(after.Compare(before).Regressions);
        Assert.Contains("NaN", regression);
        Assert.Contains("Infinity", regression);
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
    public void A_legacy_report_still_checks_call_locations_and_aggregate_defaults()
    {
        var current = WaitReport("bool ForDrop(string name, int timeout = 5);");
        var baseline = current with
        {
            Usage = JsonSerializer.Deserialize<ApiUsage>("""
                {"Members": {"Skua.Core.Interfaces.IScriptWait.ForDrop(string, int)": {
                    "Kind": "Method", "Type": "bool", "Named": [], "Defaults": ["timeout=10"],
                    "Calls": ["Probe.cs:9:12"]
                }}}
                """)!,
        };
        var (regressions, _) = current.Compare(baseline);
        Assert.Contains(regressions, change => change.Contains("Probe.cs:9:12"));
        Assert.Contains(regressions, change => change.Contains("timeout=10") && change.Contains("timeout=5"));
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
        Assert.Contains(regressions, change => change.Contains("ForDrop(string)"));
        Assert.Contains(regressions, change => change.Contains("ForDrop(object)"));
        Assert.Empty(notes);

        var changed = WaitReport("int ForDrop(string name);");
        var difference = Assert.Single(changed.Compare(before).Regressions);
        Assert.Contains("bool", difference);
        Assert.Contains("int", difference);
    }

    [Fact]
    public void Overloads_with_the_same_constructed_signature_must_each_keep_their_result_type()
    {
        static Compatibility Options(string result) => Report($$"""
            public interface IOptions<T>
            {
                bool Get(T key);
                {{result}} Get(string name);
            }
            """, "IOptions<string> options", """
            options.Get(key: "first");
            options.Get(name: "second");
            """);

        var before = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(Options("int")))!;
        Assert.Empty(Options("int").Compare(before).Regressions);
        var regression = Assert.Single(Options("long").Compare(before).Regressions);
        Assert.Contains("Get(System.String)", regression);
        Assert.Contains("int", regression);
        Assert.Contains("long", regression);
    }

    [Fact]
    public void An_added_overload_cannot_take_over_a_call_even_if_the_original_is_still_used()
    {
        const string calls = """wait.ForDrop("first"); wait.ForDrop((object)"second");""";
        var before = WaitReport("bool ForDrop(object item);", calls: calls);
        var after = WaitReport("bool ForDrop(object item); bool ForDrop(string item);", calls: calls);

        var (regressions, notes) = after.Compare(before);
        Assert.Contains(regressions, change => change.Contains("ForDrop(object)"));
        Assert.Contains(regressions, change => change.Contains("ForDrop(string)"));
        Assert.Empty(notes);
    }

    [Theory]
    [InlineData("")]
    [InlineData("""wait.ForDrop("first");""")]
    [InlineData("System.Func<string, bool> first = wait.ForDrop;")]
    public void An_api_member_cannot_take_over_a_script_extension_call(string existing)
    {
        Compatibility Probe(string inherits) => Report($$"""
            public interface IScriptWait { bool ForDrop(string name); }
            public interface IOther {{inherits}} { }
            """, "IScriptWait wait, IOther other", $$"""
            {{existing}}
            other.ForDrop("second");
            """, helpers: """
            public static class ScriptExtensions
            {
                public static bool ForDrop(this IOther other, string name) => true;
            }
            """);

        var before = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(Probe("")))!;
        var after = Probe(": IScriptWait");
        var regression = Assert.Single(after.Compare(before).Regressions);
        Assert.Contains("Probe.cs:3:", regression);
        Assert.Contains("IScriptWait.ForDrop(string)", regression);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Gained_calls_only_fail_in_helpers_used_by_successful_entries(bool knownMember)
    {
        var root = Directory.CreateTempSubdirectory();
        try
        {
            void Write(string path, string text) => File.WriteAllText(Path.Combine(root.FullName, path), text);
            Write("scripts.json", """
                [{"path":"Good.cs","name":"Good"}, {"path":"Bad.cs","name":"Bad"}, {"path":"Listed.cs","name":"Listed"}]
                """);
            Write("Good.cs", """
                //cs_include Listed.cs
                //cs_include CoreFarms.cs
                public class Good { public void ScriptMain(IScriptInterface bot) { } }
                """);
            Write("CoreFarms.cs", "//cs_include Shared.cs");
            Write("Bad.cs", """
                //cs_include Unlisted.cs
                public class Bad { public void ScriptMain(IScriptInterface bot) { Missing(); } }
                """);
            foreach (var name in new[] { "Listed", "Shared", "Unlisted" })
                Write(name + ".cs", $$"""public class {{name}} { void Run(IScriptWait wait) => wait.ForDrop("item"); }""");

            var current = Compatibility.Check(root.FullName, output);
            Assert.Equal(1, current.Compiled);
            Assert.Contains("ScriptMain", current.Entries["Listed.cs"].Error);
            var previous = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(current))!;
            Assert.Equal(["CoreFarms.cs", "Good.cs", "Listed.cs", "Shared.cs"], previous.CompiledSources!.Order());
            var wait = Assert.Single(previous.Usage.Members, pair => pair.Key.Contains(".ForDrop("));
            if (knownMember)
                wait.Value.Bindings!.Clear();
            else
                previous.Usage.Members.Remove(wait.Key);

            var (regressions, notes) = current.Compare(previous);
            Assert.Contains(regressions, change => change.StartsWith("Listed.cs:"));
            Assert.Contains(regressions, change => change.StartsWith("Shared.cs:"));
            Assert.StartsWith("Unlisted.cs:", Assert.Single(notes));
            Assert.Equal(2, regressions.Count);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Fixing_an_entry_can_add_a_call_and_its_first_omitted_default()
    {
        static Compatibility Probe(string inherits, string? error = null) => Report($$"""
            public interface IScriptWait { bool ForDrop(string name, int timeout = 10); }
            public interface IOther {{inherits}} { }
            """, "IScriptWait wait, IOther other", """
            wait.ForDrop("first", 30);
            other.ForDrop("second");
            """, error: error);

        var before = Probe("", "CS1061");
        var after = Probe(": IScriptWait");
        var (regressions, notes) = after.Compare(before);
        Assert.Empty(regressions);
        Assert.Contains(notes, note => note.Contains("Probe.cs:3:"));
        Assert.Contains(notes, note => note.Contains("timeout=10"));
    }

    [Fact]
    public void A_baseline_without_call_locations_only_compares_aggregate_usage()
    {
        var current = WaitReport("bool ForDrop(string name);");
        var baseline = current with
        {
            Usage = JsonSerializer.Deserialize<ApiUsage>("""
                {"Members": {"Skua.Core.Interfaces.IScriptWait.ForDrop(string)": {
                    "Kind": "Method", "Type": "bool", "Named": [], "Defaults": []
                }}}
                """)!,
        };
        Assert.Empty(current.Compare(baseline).Regressions);
        var extra = WaitReport("bool ForDrop(string name); bool Ready();", calls: """wait.ForDrop("item"); wait.Ready();""");
        var (regressions, notes) = extra.Compare(baseline);
        Assert.Empty(regressions);
        Assert.Contains(notes, note => note.Contains("Ready()"));
        var changed = WaitReport("int ForDrop(string name);");
        Assert.Contains("int", Assert.Single(changed.Compare(baseline).Regressions));
    }

    [Fact]
    public void A_constructor_cannot_take_over_a_call_with_the_same_constructed_signature()
    {
        static Compatibility Options(string extra = "", string assembly = "Skua.Core.Interfaces") =>
            Report($$"""
                public class Option<T>
                {
                    public Option(string name, T defaultValue, bool transient = false) { }
                    {{extra}}
                }
                """, "", """new Option<bool>("Keep", false);""", assembly);

        var before = Options();
        var after = Options("public Option(string name, bool defaultValue, bool transient = false) { }");
        var (regressions, notes) = after.Compare(before);
        Assert.Empty(notes);
        var regression = Assert.Single(regressions);
        Assert.Contains("Option<bool>.Option(string, bool, bool)", regression);
        Assert.Contains("Probe.cs", regression);

        var unused = Options("public Option(string name, int defaultValue, bool transient = false) { }", "Skua.Core");
        Assert.Empty(unused.Compare(before).Regressions);
    }

    [Theory]
    [InlineData("public class Derived : Option<bool> { public Derived() : base(false) { } }", "", true)]
    [InlineData("public class Derived() : Option<bool>(false);", "", true)]
    [InlineData("", """new Options { ["a"] = "b" };""", true)]
    [InlineData("public class Derived() : Option<bool>(false, false);", """new Options { ["a", false] = "b" };""", false)]
    public void Initializers_only_depend_on_omitted_defaults(string helpers, string calls, bool omitted)
    {
        Compatibility Options(string transient) => Report($$"""
            public class Option<T> { public Option(T value, bool transient = {{transient}}) { } }
            public class Options { public string this[string key, bool transient = {{transient}}] { set { } } }
            """, "", calls, helpers: helpers);

        var before = Options("false");
        var (regressions, _) = Options("true").Compare(before);
        if (!omitted)
        {
            Assert.Empty(regressions);
            return;
        }
        var regression = Assert.Single(regressions);
        Assert.Contains("transient=false", regression);
        Assert.Contains("transient=true", regression);
    }

    [Theory]
    [InlineData("public class Derived : TimerBase { public Derived(int id) { } }", "Probe.cs:3:50")]
    [InlineData("public class Derived : TimerBase { }", "Probe.cs:3:21")]
    [InlineData("public class Derived() : TimerBase { }", "Probe.cs:3:21")]
    [InlineData("partial class Derived { }\npartial class Derived : TimerBase { }", "Probe.cs:3:22")]
    [InlineData("partial class Derived : TimerBase { }\npartial class Derived : TimerBase { }", "Probe.cs:3:22")]
    public void Implicit_base_calls_keep_the_selected_default(string derived, string site)
    {
        Compatibility Timer(int seconds) => Report($$"""
            public class TimerBase
            {
                protected TimerBase(string name) { }
                protected TimerBase(int seconds = {{seconds}}) { }
            }
            """, "", "", helpers: derived);

        var before = Timer(9);
        var baseline = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(before))!;
        Assert.Empty(before.Compare(baseline).Regressions);
        var regression = Assert.Single(Timer(7).Compare(baseline).Regressions);
        Assert.StartsWith($"{site} ", regression);
        Assert.Contains("TimerBase.TimerBase(int)", regression);
        Assert.Contains("0:seconds=9", regression);
        Assert.Contains("0:seconds=7", regression);
        var constructor = Assert.Single(baseline.Usage.Members, pair => pair.Key.Contains(".TimerBase("));
        Assert.Single(constructor.Value.Locations()!);
    }

    [Fact]
    public void Only_implicit_base_calls_use_the_caller_line_default()
    {
        var timers = Report("""
            public class TimerBase
            {
                protected TimerBase([System.Runtime.CompilerServices.CallerLineNumber] int line = 9) { }
            }
            """, "", "", helpers: """
            class Written : TimerBase { public Written() { } public Written(int id) : this() { } }
            class Synthesized : TimerBase { }
            class Explicit : TimerBase { public Explicit() : base() { } }
            """);
        var constructor = Assert.Single(timers.Usage.Members, pair => pair.Key.Contains(".TimerBase(")).Value;
        Assert.Equal(["line=5", "line=9"], constructor.Defaults);
        Assert.Equal(3, constructor.Locations()!.Count());
    }

    [Theory]
    [InlineData("public class Derived : TimerBase { public Derived() { } }")]
    [InlineData("public class Derived : TimerBase { }")]
    public void A_parameterless_overload_can_take_over_an_implicit_base_call(string derived)
    {
        Compatibility Timer(string extra) => Report($$"""
            public class TimerBase
            {
                protected TimerBase(int seconds = 9) { }
                {{extra}}
            }
            """, "", "", helpers: derived);

        var before = Timer("");
        var after = Timer("protected TimerBase() { }");
        var (regressions, notes) = after.Compare(before);
        Assert.Empty(notes);
        Assert.Contains(regressions, change => change.Contains("TimerBase.TimerBase(int)"));
        Assert.Contains(regressions, change => change.Contains("TimerBase.TimerBase()"));
    }

    [Theory]
    [InlineData("[Delay] public class Derived { }", "")]
    [InlineData("", "new Delays { 1, { 2, 3 } };")]
    public void Attributes_and_collection_elements_keep_their_omitted_defaults(string helpers, string calls)
    {
        Compatibility Delays(int seconds) => Report($$"""
            public class DelayAttribute : System.Attribute { public DelayAttribute(int seconds = {{seconds}}) { } }
            public class Delays : System.Collections.IEnumerable
            {
                public System.Collections.IEnumerator GetEnumerator() => null;
                public void Add(int id, int seconds = {{seconds}}) { }
            }
            """, "", calls, helpers: helpers);

        var regression = Assert.Single(Delays(7).Compare(Delays(9)).Regressions);
        Assert.Contains("seconds=9", regression);
        Assert.Contains("seconds=7", regression);
    }

    [Theory]
    [InlineData("{}")]
    [InlineData("null")]
    public void Older_reports_can_gain_an_implicit_call_and_its_first_default(string bindings)
    {
        var current = Report("public class TimerBase { public TimerBase(int seconds = 9) { } }",
            "", "", helpers: "class Derived : TimerBase { }");
        var previous = current with
        {
            Usage = JsonSerializer.Deserialize<ApiUsage>($$"""
                {
                    "Initializers": [],
                    "Members": {
                        "Skua.Core.Interfaces.TimerBase.TimerBase(int)": {
                            "Kind": "Method", "Type": "void", "Named": [], "Defaults": [], "Bindings": {{bindings}}
                        }
                    }
                }
                """)!,
        };

        var (regressions, notes) = current.Compare(previous);
        Assert.Empty(regressions);
        Assert.Contains(notes, note => note.Contains("seconds=9"));
    }

    [Fact]
    public void An_older_report_still_flags_an_explicit_call_inside_a_newly_tracked_collection_element()
    {
        var current = Report("""
            public class Delays : System.Collections.IEnumerable
            {
                public System.Collections.IEnumerator GetEnumerator() => null;
                public void Add(int seconds) { }
                public static int Read() => 1;
            }
            """, "", "new Delays { Delays.Read() };");
        var previous = current with
        {
            Usage = JsonSerializer.Deserialize<ApiUsage>("""{"Initializers": [], "Members": {}}""")!,
        };

        var (regressions, notes) = current.Compare(previous);
        Assert.Contains(regressions, change => change.Contains(".Read()"));
        Assert.Contains(notes, note => note.Contains(".Add(int)"));
        Assert.DoesNotContain(regressions, change => change.Contains(".Add(int)"));
    }

    [Fact]
    public void Older_reports_still_flag_indexer_gains_outside_initializers()
    {
        var current = Report(
            "public class Options { public string this[string key] { set { } } }", "Options options", """
            options["a"] = "b";
            new Options { ["a"] = "b" };
            """);

        var previous = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(current))!;
        var indexer = Assert.Single(previous.Usage.Members, pair => pair.Key.Contains(".this[")).Value;
        indexer.Bindings!.Clear();
        Assert.Equal(2, current.Compare(previous).Regressions.Count);

        var legacy = previous with { Usage = new ApiUsage { Members = previous.Usage.Members } };
        var (regressions, notes) = current.Compare(legacy);
        Assert.StartsWith("Probe.cs:2:", Assert.Single(regressions));
        Assert.StartsWith("Probe.cs:3:", Assert.Single(notes));
    }

    [Fact]
    public void Each_call_must_keep_its_omitted_arguments_even_if_the_aggregate_defaults_match()
    {
        const string calls = """
            bot.Map.Jump("Cell", "Pad");
            bot.Map.Jump("Cell", "Pad", false);
            """;
        var before = JumpReport("bool autoCorrect = true, bool clientOnly = false", calls);
        var after = JumpReport("bool clientOnly = false, bool autoCorrect = true", calls);
        var baseline = JsonSerializer.Deserialize<Compatibility>(JsonSerializer.Serialize(before))!;
        Assert.Empty(before.Compare(baseline).Regressions);
        var (regressions, notes) = after.Compare(baseline);
        Assert.Empty(notes);
        var second = Assert.Single(regressions, change => change.Contains("Probe.cs:3:"));
        Assert.Contains("3:clientOnly=false", second);
        Assert.Contains("3:autoCorrect=true", second);
    }

    [Theory]
    [InlineData("""bot.Map.Jump("Cell", "Pad", false, true);""", true)]
    [InlineData("""bot.Map.Jump("Cell", "Pad", autoCorrect: false, clientOnly: true);""", false)]
    public void Swapping_parameters_changes_positional_arguments_but_preserves_explicit_names(string calls, bool changed)
    {
        var before = JumpReport("bool autoCorrect = true, bool clientOnly = false", calls);
        var after = JumpReport("bool clientOnly = false, bool autoCorrect = true", calls);
        Assert.Equal(changed, after.Compare(before).Regressions.Any());
    }

    private static Compatibility JumpReport(string flags, string calls) =>
        Report($$"""
            public interface IScriptInterface { IScriptMap Map { get; } }
            public interface IScriptMap { void Jump(string cell, string pad, {{flags}}); }
            """, "IScriptInterface bot", calls);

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
        string calls = """wait.ForDrop("item");""") =>
        Report($"public interface IScriptWait {{ {method} }}", "IScriptWait wait", calls, assembly);

    private static Compatibility Report(string declarations, string parameters, string calls,
        string assembly = "Skua.Core.Interfaces", string helpers = "", string? error = null)
    {
        var runtime = MetadataReference.CreateFromFile(typeof(object).Assembly.Location);
        var library = new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary);
        var api = CSharpCompilation.Create(assembly, [CSharpSyntaxTree.ParseText($$"""
            namespace Skua.Core.Interfaces;
            {{declarations}}
            """)], [runtime], library);
        var script = CSharpSyntaxTree.ParseText($$"""
            using Skua.Core.Interfaces;
            public class Probe { public void ScriptMain({{parameters}}) { {{calls}} } }
            {{helpers}}
            """, path: "Probe.cs");
        var compilation = CSharpCompilation.Create("Entry", [script], [runtime, api.ToMetadataReference()], library);
        var errors = compilation.GetDiagnostics().Where(d => d.Severity == DiagnosticSeverity.Error);
        if (error is null)
            Assert.Empty(errors);
        else
            Assert.Equal(error, Assert.Single(errors).Id);
        var report = new Compatibility(null, "same inputs", 1, 1, [])
        {
            Entries = { ["Probe.cs"] = error is null ? new("Probe", null, []) : new(null, "failed", [error]) },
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
    public void Inventory_ignores_runner_helpers_but_keeps_script_calls()
    {
        var usage = Inspect("""
            async void Run() { await Task.Yield(); bot.Wait.ForDrop("item"); }
            new Thread(Run).Start();
            Action open = () => Process.Start(string.Empty);
            new Process()?.Start();
            """);

        Assert.DoesNotContain(usage.Members.Keys, key => key.Contains("Mira.Skua.Bot.Faults") || key.Contains("ProcessLaunch"));
        Assert.Contains(usage.Members.Keys, key => key.Contains("IScriptWait.ForDrop("));
    }

    [Fact]
    public void Skipped_launches_keep_later_bindings_in_the_same_columns()
    {
        static Compatibility Scan(string body) => new(null, "same inputs", 1, 1, []) { Usage = Inspect(body) };

        var baseline = Scan("""; bot.Wait.ForDrop("item");""");
        var current = Scan("""Process.Start(string.Empty); bot.Wait.ForDrop("item");""");

        Assert.Empty(current.Compare(baseline).Regressions);
    }

    [Fact]
    public void Inventory_counts_dynamic_arguments_constructors_and_conditional_indexers_once()
    {
        var usage = Inspect("""
            dynamic d = bot;
            d.Consume(d.Inner);
            _ = d?[3];
            new Option<bool>("Keep", "Keep", "", d);
            """);

        Assert.Equal(["Consume(1)", "Inner", "[]", "new Skua.Core.Options.Option<bool>(4)"],
            usage.Dynamic.Select(item => item.Split(" at ")[0]));
        Assert.DoesNotContain(usage.Members.Keys, key => key.Contains(".Option("));
    }

    [Fact]
    public void Inventory_combines_extension_and_static_calls_with_the_same_inferred_type()
    {
        var usage = Inspect("""
            int[] items = [1, 2];
            items.Swap(indexA: 0, indexB: 1);
            EnumerableExtensions.Swap(items, indexA: 0, indexB: 1);
            """);

        var swap = Assert.Single(usage.Members, item => item.Key.Contains(".Swap"));
        Assert.StartsWith("Skua.Core.Utils.EnumerableExtensions.Swap<int>(", swap.Key);
        Assert.Equal("System.Collections.Generic.IList<int>", swap.Value.Type);
        Assert.Equal(["indexA", "indexB"], swap.Value.Named);
        Assert.NotNull(swap.Value.Bindings);
        Assert.Equal(2, Assert.Single(swap.Value.Bindings).Value.Count);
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

            var cache = Path.Combine(root.FullName, "cache");
            Compiler.Compile(root.FullName, cache, "Guard.cs");
            Assert.True(File.Exists(marker));
            var cached = new Compiler(root.FullName, cache).CompileOnly("Guard.cs");
            Assert.Equal(["CoreFarms.cs", "Guard.cs", "Shared.cs"], cached.Sources.Order());
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }
}
