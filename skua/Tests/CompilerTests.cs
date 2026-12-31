using System.Text.Json.Nodes;

namespace Mira.Skua.Tests;

public class CompilerTests : IDisposable
{
    private readonly ScriptHome home = new();

    public void Dispose() => home.Dispose();

    [Theory]
    [InlineData("Action run = () => Process.Start(string.Empty); run(); return true;")]
    [InlineData("void Run() => process.Start(); Run(); return true;")]
    [InlineData("Process missing = null; return process?.Start() == false && missing?.Start() is null;")]
    [InlineData("return Process.Start(string.Empty) is null && !process.Start() && new Job().Start();")]
    public void Process_launches_are_skipped_in_statements_and_expressions(string body)
    {
        home.Write("Probe.cs", $$"""
            public class Job { public bool Start() => true; }
            public class Probe
            {
                public List<IOption> Options = [new Option<bool>("Skipped", "Skipped", "", Skipped())];
                private static bool Skipped()
                {
                    using var process = new Process();
                    {{body}}
                }
                public void ScriptMain(IScriptInterface bot) { }
            }
            """);
        var options = home.Compile("Probe.cs")["options"]!;
        Assert.Null(options["unread"]);
        Assert.True(options["fields"]![0]!["default"]!.GetValue<bool>());
    }

    [Theory]
    [InlineData("""[{"Name":"Moon"},{"Name":"Sun"}]""", "", "Moon,Sun")]
    [InlineData("\uFEFF[{\"Name\":\"Étoile\"}]", "", "Étoile")]
    [InlineData("", "", "null")]
    [InlineData("""[{"Name":"Moon"}""", "", "JsonSerializationException")]
    [InlineData("""[{"Name":"Moon"}] extra""", "", "JsonReaderException")]
    [InlineData(null, "", "FileNotFoundException")]
    [InlineData("""[{"Name":"Moon","Level":3}]""",
        "JsonConvert.DefaultSettings = () => new() { MissingMemberHandling = MissingMemberHandling.Error };", "JsonSerializationException")]
    public void Parsing_a_whole_file_gives_scripts_the_same_result(string? json, string setup, string expected)
    {
        var path = Path.Combine(home.Root.FullName, "quests.json");
        if (json is not null)
            File.WriteAllText(path, json);
        home.Write("Reader.cs", $$"""
            public class Entry { public string Name { get; set; } }
            public class Reader
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    {{setup}}
                    bot.Log(Read(() => JsonConvert.DeserializeObject<List<Entry>?>(value: File.ReadAllText(path: @"{{path}}"))));
                    bot.Log(Read(() => { var text = File.ReadAllText(@"{{path}}"); return JsonConvert.DeserializeObject<List<Entry>?>(text); }));
                }
                private static string Read(Func<List<Entry>?> load)
                {
                    try { return load() is { } entries ? string.Join(',', entries.Select(entry => entry.Name)) : "null"; }
                    catch (Exception error) { return error.GetType().Name; }
                }
            }
            """);
        var game = new Offline();

        Assert.Equal("completed", ScriptHome.Run(home.Start("Reader.cs"), game).Kind);

        Assert.Equal([expected, expected], game.Logs.Select(log => log.Text));
    }

    [Fact]
    public void Parsing_a_whole_file_keeps_script_lines_and_lets_the_script_replace_the_file()
    {
        var path = Path.Combine(home.Root.FullName, "quests.json");
        const int size = 4 << 20;
        File.WriteAllText(path, "[{\"Name\":\"Moon\"}," + new string(' ', size) + "{\"Name\":\"Sun\"}]");
        home.Write("Reader.cs", $$"""
            public class Entry
            {
                private string name;
                public string Name { get => name; set { name = value; File.WriteAllText(@"{{path}}", "[]"); } }
            }
            public class Reader
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    var before = GC.GetAllocatedBytesForCurrentThread();
                    var entries = JsonConvert.DeserializeObject<List<Entry>?>(
                        File.ReadAllText(@"{{path}}") // The whole file.
                    );
                    var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                    bot.Log(string.Join(',', entries.Select(entry => entry.Name)));
                    bot.Log(allocated.ToString());
                    try
                    {
                        Newtonsoft.Json.
                            JsonConvert.DeserializeObject<List<Entry>>(File
                                .ReadAllText("missing.json"));
                    }
                    catch (FileNotFoundException) { }
                    throw new Exception("Line 24");
                }
            }
            """);
        var game = new Offline();

        var outcome = ScriptHome.Run(home.Start("Reader.cs"), game);

        var logs = game.Logs.ToList();
        Assert.Equal("Moon,Sun", logs[0].Text);
        Assert.InRange(long.Parse(logs[1].Text), 0, size / 4);
        Assert.Contains("Reader.cs:line 24", outcome.Stack);
    }

    [Fact]
    public void Copying_a_valid_build_or_its_options_cannot_change_another_script()
    {
        string Compile(int count)
        {
            var result = home.Compile($"{count}.cs");
            Assert.Equal(count, result["options"]!["fields"]![0]!["default"]!.GetValue<int>());
            return Path.GetDirectoryName(result["assembly"]!.ToString())!;
        }
        foreach (var count in new[] { 7, 11 })
            home.Write($"{count}.cs", $$"""
                public class Probe
                {
                    public List<IOption> Options = [new Option<int>("Count", "Count", "", {{count}})];
                    public void ScriptMain(IScriptInterface bot) => bot.Log("{{count}}");
                }
                """);

        var seven = Compile(7);
        var eleven = Compile(11);
        var expected = File.ReadAllBytes(Path.Combine(seven, "Entry.dll"));
        foreach (var file in Directory.GetFiles(eleven, "options.json*"))
            File.Copy(file, Path.Combine(seven, Path.GetFileName(file)), overwrite: true);
        Compile(7);

        Directory.Delete(seven, recursive: true);
        Directory.Move(eleven, seven);
        Compile(7);
        Assert.Equal(expected, File.ReadAllBytes(Path.Combine(seven, "Entry.dll")));
    }

    [Fact]
    public void A_touched_include_reuses_discovery_until_its_target_or_text_changes()
    {
        var described = Path.Combine(home.Root.FullName, "described");
        var helper = Path.Combine(home.Scripts, "Helper.cs");
        var first = Path.Combine(home.Root.FullName, "First.cs");
        var second = Path.Combine(home.Root.FullName, "Second.cs");
        File.WriteAllText(first, "public class Helper { public const int Count = 7; }");
        File.Copy(first, second);
        File.CreateSymbolicLink(helper, first);
        home.Write("Probe.cs", $$"""
            //cs_include Helper.cs
            public class Probe
            {
                public Probe() => File.AppendAllText(@"{{described}}", "x");
                public List<IOption> Options = [new Option<int>("Count", "Count", "", Helper.Count)];
                public void ScriptMain(IScriptInterface bot) { }
            }
            """);
        string Compile(int count)
        {
            var result = home.Compile("Probe.cs");
            Assert.Equal(count, result["options"]!["fields"]![0]!["default"]!.GetValue<int>());
            return result["assembly"]!.ToString();
        }

        var original = Compile(7);
        File.SetLastWriteTimeUtc(first, DateTime.UtcNow.AddDays(-1));
        Assert.Equal(original, Compile(7));
        Assert.Equal("x", File.ReadAllText(described));
        File.Copy(first, first + ".tmp");
        File.Move(first + ".tmp", first, overwrite: true);
        Assert.Equal(original, Compile(7));
        Assert.Equal("x", File.ReadAllText(described));
        File.Delete(helper);
        File.CreateSymbolicLink(helper, second);
        Assert.NotEqual(original, Compile(7));
        File.WriteAllText(second, "public class Helper { public const int Count = 11; }");
        Assert.Equal("xx", File.ReadAllText(described));
        Compile(11);
        Assert.Equal("xxx", File.ReadAllText(described));
    }

    [Fact]
    public void Damaged_builds_and_options_are_replaced_before_reuse()
    {
        home.Write("CoreFarms.cs", "public class Farm { public const int Count = 7; }");
        home.Write("Probe.cs", """
            //cs_include CoreFarms.cs
            public class Probe
            {
                public List<IOption> Options = [new Option<int>("Count", "Count", "", Farm.Count)];
                public void ScriptMain(IScriptInterface bot) {}
            }
            """);

        var first = home.Compile("Probe.cs");
        var entry = first["assembly"]!.ToString();
        var folder = Path.GetDirectoryName(entry)!;
        var core = first["core"]!.ToString();
        var expectedCore = File.ReadAllBytes(core);
        var expectedEntry = File.ReadAllBytes(entry);
        File.WriteAllText(core + ".tmp", "broken");
        File.Move(core + ".tmp", core, overwrite: true);
        File.Delete(entry);
        File.WriteAllText(Path.Combine(folder, "class.txt"), "Other");
        home.Compile("Probe.cs");
        Assert.Equal(expectedCore, File.ReadAllBytes(core));
        Assert.Equal(expectedEntry, File.ReadAllBytes(entry));

        File.WriteAllText(Path.Combine(folder, "options.json"), """{"fields":[]}""");
        var repaired = home.Compile("Probe.cs");
        Assert.Equal("Probe", repaired["class"]!.ToString());
        Assert.Equal(7, repaired["options"]!["fields"]![0]!["default"]!.GetValue<int>());
    }

    [Fact]
    public void Cyclic_includes_cache_each_selected_class_and_its_options_separately()
    {
        var described = Path.Combine(home.Root.FullName, "described");
        void Write(string name, string other) => home.Write(name + ".cs", $$"""
            //cs_include Scripts/{{other}}.cs
            public class {{name}}
            {
                public {{name}}() => File.AppendAllText(@"{{described}}", "{{name}}");
                public List<IOption> Options = [new Option<bool>("Keep{{name}}", "Keep", "", true)];
                public void ScriptMain(IScriptInterface bot) { }
            }
            """);
        Write("A", "B");
        Write("B", "A");

        string Compile(string name)
        {
            var result = home.Compile(name + ".cs");
            Assert.Equal(name, result["class"]!.ToString());
            Assert.Equal("Keep" + name, result["options"]!["fields"]![0]!["key"]!.ToString());
            return result["assembly"]!.ToString();
        }

        var first = Compile("A");
        Assert.NotEqual(first, Compile("B"));
        Assert.Equal(first, Compile("A"));
        Assert.Equal("AB", File.ReadAllText(described));
    }

    [Fact]
    public void Selecting_a_shared_helper_returns_a_compile_failure()
    {
        home.Write("CoreFarms.cs",
            "public class Farm { public void ScriptMain(IScriptInterface bot) { } }");
        var failure = Assert.Throws<Compiler.Failure>(() =>
            home.Compile("CoreFarms.cs"));

        Assert.Equal("CoreFarms.cs is a shared helper.", failure.Json()["message"]!.ToString());
        Assert.Empty(failure.Diagnostics);
    }

    [Fact]
    public void Options_that_could_not_be_read_are_read_again_next_time()
    {
        var ready = Path.Combine(home.Root.FullName, "ready");
        home.Write("Flaky.cs", $$"""
            public class Flaky
            {
                public List<IOption> Options = new() { new Option<bool>("Collect", "Collect", "", true) };

                public Flaky()
                {
                    if (!File.Exists(@"{{ready}}"))
                        throw new InvalidOperationException("The game isn't ready.");
                }

                public void ScriptMain(IScriptInterface bot) { }
            }
            """);

        var first = home.Compile("Flaky.cs");
        File.WriteAllText(ready, string.Empty);
        var second = home.Compile("Flaky.cs");

        Assert.Empty(first["options"]!["fields"]!.AsArray());
        Assert.Contains("The game isn't ready.", first["options"]!["unread"]!.ToString());
        Assert.Equal("Collect", second["options"]!["fields"]![0]!["key"]!.ToString());
        Assert.Null(second["options"]!["unread"]);
    }

    [Fact]
    public void A_script_outside_the_scripts_folder_includes_from_it_and_from_absolute_paths()
    {
        var local = Directory.CreateDirectory(Path.Combine(home.Root.FullName, "Mine")).FullName;
        var ignored = Directory.CreateDirectory(Path.Combine(home.Scripts, "Unrelated"));
        Directory.CreateSymbolicLink(Path.Combine(ignored.FullName, "Loop"), ignored.FullName);
        home.Write("Helper.cs", "public static class Helper { public static int Two => 2; }");
        home.Write("Other.cs", "//cs_include Scripts/Helper.cs\npublic static class Other { public static int Four => Helper.Two * 2; }");
        var mine = Path.Combine(local, "Mine.cs");
        File.WriteAllText(mine, "public static class Mine { public static int Three => 3; }");
        var entry = Path.Combine(local, "Gold.cs");
        File.WriteAllText(entry, $$"""
            //cs_include {{Path.Combine(home.Scripts, "Helper.cs")}}
            //cs_include Scripts/Other.cs
            //cs_include {{mine}}
            public class Gold
            {
                public int Seven => Other.Four + Mine.Three;

                public void ScriptMain(IScriptInterface bot) { }
            }
            """);

        var compiled = home.Compile(entry);

        Assert.Equal("Gold", compiled["class"]!.ToString());
        Assert.Equal(
            [entry, mine, Path.Combine(home.Scripts, "Helper.cs"), Path.Combine(home.Scripts, "Other.cs")],
            compiled["sources"]!.AsObject().Select(pair => pair.Key).Order(StringComparer.Ordinal));
        Assert.True(File.Exists(compiled["assembly"]!.ToString()));
    }

    [Fact]
    public void Scripts_is_a_real_folder_in_an_entry_path_and_a_prefix_in_an_include()
    {
        Directory.CreateDirectory(Path.Combine(home.Scripts, "Scripts"));
        home.Write("Gold.cs", "public class Other { public void ScriptMain(IScriptInterface bot) {} }");
        home.Write("Helper.cs", "public class Helper {}");
        home.Write("Scripts/Gold.cs", """
            //cs_include Scripts/Helper.cs
            public class Gold : Helper { public void ScriptMain(IScriptInterface bot) {} }
            """);

        Assert.Equal("Gold", home.Compile("Scripts/Gold.cs")["class"]!.ToString());
    }

    [Fact]
    public void Discovery_tracks_the_core_files_it_read_and_the_ones_it_could_not_find()
    {
        var helpers = home.Root.CreateSubdirectory("Helpers");
        var linked = Directory.CreateSymbolicLink(Path.Combine(home.Root.FullName, "Linked"), helpers.FullName);
        var original = Path.Combine(helpers.FullName, "Original.cs");
        var core = Path.Combine(home.Scripts, "CoreBots.cs");
        var farms = Path.Combine(home.Scripts, "CoreFarms.cs");
        File.WriteAllText(original, """
            public partial class CoreBots
            {
                void AprilFools() {} void UserSpecificMessages() {} void CollectData() {}
                void SkuaVersionCheckerAsync() {} void AutoReport() {}
                public int Count { get; private set; } = 1;
                partial void Configure();
                public CoreBots() { Configure(); }
            }
            """);
        File.CreateSymbolicLink(core, Path.Combine(linked.FullName, "Original.cs"));
        home.Write("Quest.cs", """
            //cs_include CoreBots.cs
            public class Quest
            {
                public List<IOption> Options = [new Option<int>("Count", "Count", "", new CoreBots().Count)];
                public void ScriptMain(IScriptInterface bot) {}
            }
            """);

        var first = home.Compile("Quest.cs");
        Assert.Equal(1, first["options"]!["fields"]![0]!["default"]!.GetValue<int>());
        var sources = first["sources"]!.AsObject();
        Assert.EndsWith($"/{home.Root.Name}/Helpers/Original.cs", sources[core]!.ToString(), StringComparison.Ordinal);
        Assert.True(sources.ContainsKey(farms));
        Assert.Null(sources[farms]);
        var hashes = first["sourceHashes"]!.AsObject();
        Assert.Equal(Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(File.ReadAllBytes(original))),
            hashes[core]!.ToString());
        Assert.False(hashes.ContainsKey(farms));

        File.WriteAllText(farms, "public partial class CoreBots { partial void Configure() { Count = 9; } }");
        var second = home.Compile("Quest.cs");
        Assert.Equal(9, second["options"]!["fields"]![0]!["default"]!.GetValue<int>());
        Assert.EndsWith($"/{home.Root.Name}/Scripts/CoreFarms.cs", second["sources"]![farms]!.ToString(), StringComparison.Ordinal);
    }

    [Fact]
    public void A_compile_deletes_builds_unused_for_a_week_and_keeps_the_ones_it_uses()
    {
        home.Write("Idle.cs", "public class Idle { public void ScriptMain(IScriptInterface bot) { } }");
        var used = Path.GetDirectoryName(home.Compile("Idle.cs")["assembly"]!.ToString())!;
        var stale = Directory.CreateDirectory(Path.Combine(home.Cache, "stale")).FullName;
        var recent = Directory.CreateDirectory(Path.Combine(home.Cache, "recent")).FullName;
        var interrupted = Directory.CreateDirectory(Path.Combine(home.Cache, "entry.tmp-abandoned")).FullName;
        var active = Directory.CreateDirectory(Path.Combine(home.Cache, "entry.tmp-active")).FullName;
        Directory.SetLastWriteTimeUtc(interrupted, DateTime.UtcNow.AddMinutes(-3));
        var weekAgo = DateTime.UtcNow - TimeSpan.FromDays(8);
        Directory.SetLastWriteTimeUtc(stale, weekAgo);
        Directory.SetLastWriteTimeUtc(used, weekAgo);

        home.Compile("Idle.cs");

        Assert.False(Directory.Exists(interrupted));
        Assert.True(Directory.Exists(active));
        Assert.False(Directory.Exists(stale));
        Assert.True(Directory.Exists(recent));
        Assert.True(Directory.Exists(used));
    }

    [Fact]
    public void A_build_that_could_only_be_partly_deleted_is_built_again()
    {
        try
        {
            home.Write("Idle.cs", "public class Idle { public void ScriptMain(IScriptInterface bot) { } }");
            home.Write("Other.cs", "public class Other { public void ScriptMain(IScriptInterface bot) { } }");
            var idle = Path.GetDirectoryName(home.Compile("Idle.cs")["assembly"]!.ToString())!;
            var locked = Directory.CreateDirectory(Path.Combine(idle, "locked")).FullName;
            File.WriteAllText(Path.Combine(locked, "kept"), string.Empty);
            File.SetUnixFileMode(locked, UnixFileMode.UserRead | UnixFileMode.UserExecute);
            Directory.SetLastWriteTimeUtc(idle, DateTime.UtcNow - TimeSpan.FromDays(8));

            home.Compile("Other.cs");
            var leftover = Assert.Single(Directory.EnumerateDirectories(home.Cache), folder => folder.Contains(".pruned-"));
            var again = home.Compile("Idle.cs")["assembly"]!.ToString();
            home.Compile("Other.cs");
            Assert.True(Directory.Exists(leftover));
            Unlock(home.Root);
            home.Compile("Other.cs");

            Assert.True(File.Exists(again));
            Assert.DoesNotContain(Directory.EnumerateDirectories(home.Cache), folder => folder.Contains(".pruned-"));
        }
        finally
        {
            Unlock(home.Root);
        }
    }

    [Fact]
    public void Includes_prefer_an_installed_package_over_a_copy_in_the_scripts_folder()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var home = root.FullName;
            var scripts = Path.Combine(home, "Scripts");
            void Write(string path, string text)
            {
                Directory.CreateDirectory(Path.GetDirectoryName(Path.Combine(home, path))!);
                File.WriteAllText(Path.Combine(home, path), text);
            }
            string Probe(string count, params string[] includes) => $$"""
                {{string.Join("\n", includes.Select(include => "//cs_include " + include))}}
                public class Probe
                {
                    public List<IOption> Options = [new Option<int>("Count", "Count", "", {{count}})];
                    public void ScriptMain(IScriptInterface bot) { }
                }
                """;
            (int Count, JsonObject Sources) Compile(string entry)
            {
                var result = Compiler.Compile(scripts, Path.Combine(home, "cache"), entry, ["Pack"]);
                return (result["options"]!["fields"]![0]!["default"]!.GetValue<int>(), result["sources"]!.AsObject());
            }
            string Helper(string name, int count) => $"public static class {name} {{ public const int Count = {count}; }}";

            Write("Scripts/Farm/Gold.cs", Helper("Gold", 1));
            Write("Scripts/Bare.cs", Helper("Bare", 2));
            Write("Bare.cs", Helper("Bare", 50));
            Write("Farm/Gold.cs", Helper("Gold", 500));
            Write("Scripts/Pack/Helper.cs", Helper("Helper", 10));
            Write("Scripts/Pack/Local.cs", Helper("Local", 100));
            Write("Scripts/Mixed.cs", Probe(
                "Gold.Count + Bare.Count + Helper.Count + Local.Count",
                "Scripts/Farm/Gold.cs", "Bare.cs", "Scripts/pack/helper.cs", "Pack\\Local.cs"));

            var (copied, before) = Compile("Mixed.cs");
            Assert.Equal(113, copied);
            Assert.True(before.ContainsKey(Path.Combine(scripts, "Pack", "Helper.cs")));
            Assert.Contains(before, source => source is { Key: var path, Value: null }
                && path.Equals(Path.Combine(home, "Pack", "Helper.cs"), StringComparison.OrdinalIgnoreCase));

            Write("Pack/Helper.cs", Helper("Helper", 20));
            var entry = Path.Combine(home, "Pack", "Run.cs");
            Write("Pack/Run.cs", Probe("Helper.Count + 5", "Scripts/Pack/Helper.cs"));

            var (installed, after) = Compile("Mixed.cs");
            Assert.Equal(123, installed);
            Assert.EndsWith("/Pack/Helper.cs", after[Path.Combine(home, "Pack", "Helper.cs")]!.ToString(), StringComparison.Ordinal);
            Assert.False(after.ContainsKey(Path.Combine(scripts, "Pack", "Helper.cs")));
            Assert.True(after.ContainsKey(Path.Combine(home, "Pack", "Local.cs")));
            Assert.Null(after[Path.Combine(home, "Pack", "Local.cs")]);
            Assert.True(after.ContainsKey(Path.Combine(scripts, "Farm", "Gold.cs")));

            Assert.Equal(25, Compile(entry).Count);

            Write("Pack/Helper.cs", Helper("Helper", 30));
            Assert.Equal(133, Compile("Mixed.cs").Count);
            Directory.Delete(Path.Combine(home, "Pack"), recursive: true);
            Assert.Equal(113, Compile("Mixed.cs").Count);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Installed_scripts_can_include_each_other()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var pack = root.CreateSubdirectory("Pack").FullName;
            foreach (var (name, other) in new[] { ("A", "B"), ("B", "A") })
                File.WriteAllText(Path.Combine(pack, name + ".cs"), $$"""
                    //cs_include Scripts/Pack/{{other}}.cs
                    public class {{name}} { public void ScriptMain(IScriptInterface bot) { } }
                    """);

            var compiled = Compiler.Compile(
                scripts, Path.Combine(root.FullName, "cache"), Path.Combine(pack, "A.cs"), ["Pack"]);

            Assert.Equal("A", compiled["class"]!.ToString());
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    private static void Unlock(DirectoryInfo root)
    {
        foreach (var directory in root.EnumerateDirectories("locked", SearchOption.AllDirectories))
            File.SetUnixFileMode(directory.FullName, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
    }
}
