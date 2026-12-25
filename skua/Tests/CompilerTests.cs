using System.Text.Json.Nodes;

namespace Mira.Skua.Tests;

public class CompilerTests
{
    [Fact]
    public void Copying_a_valid_build_or_its_options_cannot_change_another_script()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var cache = Path.Combine(root.FullName, "cache");
            string Compile(int count)
            {
                var result = Compiler.Compile(scripts, cache, $"{count}.cs");
                Assert.Equal(count, result["options"]!["fields"]![0]!["default"]!.GetValue<int>());
                return Path.GetDirectoryName(result["assembly"]!.ToString())!;
            }
            foreach (var count in new[] { 7, 11 })
                File.WriteAllText(Path.Combine(scripts, $"{count}.cs"), $$"""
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
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_touched_include_reuses_discovery_until_its_target_or_text_changes()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var cache = Path.Combine(root.FullName, "cache");
            var described = Path.Combine(root.FullName, "described");
            var helper = Path.Combine(scripts, "Helper.cs");
            var first = Path.Combine(root.FullName, "First.cs");
            var second = Path.Combine(root.FullName, "Second.cs");
            File.WriteAllText(first, "public class Helper { public const int Count = 7; }");
            File.Copy(first, second);
            File.CreateSymbolicLink(helper, first);
            File.WriteAllText(Path.Combine(scripts, "Probe.cs"), $$"""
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
                var result = Compiler.Compile(scripts, cache, "Probe.cs");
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
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Damaged_builds_and_options_are_replaced_before_reuse()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var cache = Path.Combine(root.FullName, "cache");
            File.WriteAllText(Path.Combine(scripts, "CoreFarms.cs"), "public class Farm { public const int Count = 7; }");
            File.WriteAllText(Path.Combine(scripts, "Probe.cs"), """
                //cs_include CoreFarms.cs
                public class Probe
                {
                    public List<IOption> Options = [new Option<int>("Count", "Count", "", Farm.Count)];
                    public void ScriptMain(IScriptInterface bot) {}
                }
                """);

            var first = Compiler.Compile(scripts, cache, "Probe.cs");
            var entry = first["assembly"]!.ToString();
            var folder = Path.GetDirectoryName(entry)!;
            var core = first["core"]!.ToString();
            var expectedCore = File.ReadAllBytes(core);
            var expectedEntry = File.ReadAllBytes(entry);
            File.WriteAllText(core + ".tmp", "broken");
            File.Move(core + ".tmp", core, overwrite: true);
            File.Delete(entry);
            File.WriteAllText(Path.Combine(folder, "class.txt"), "Other");
            Compiler.Compile(scripts, cache, "Probe.cs");
            Assert.Equal(expectedCore, File.ReadAllBytes(core));
            Assert.Equal(expectedEntry, File.ReadAllBytes(entry));

            File.WriteAllText(Path.Combine(folder, "options.json"), """{"fields":[]}""");
            var repaired = Compiler.Compile(scripts, cache, "Probe.cs");
            Assert.Equal("Probe", repaired["class"]!.ToString());
            Assert.Equal(7, repaired["options"]!["fields"]![0]!["default"]!.GetValue<int>());
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Cyclic_includes_cache_each_selected_class_and_its_options_separately()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            var cache = Path.Combine(root.FullName, "cache");
            var described = Path.Combine(root.FullName, "described");
            void Write(string name, string other) => File.WriteAllText(Path.Combine(scripts, name + ".cs"), $$"""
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
                var result = Compiler.Compile(scripts, cache, name + ".cs");
                Assert.Equal(name, result["class"]!.ToString());
                Assert.Equal("Keep" + name, result["options"]!["fields"]![0]!["key"]!.ToString());
                return result["assembly"]!.ToString();
            }

            var first = Compile("A");
            Assert.NotEqual(first, Compile("B"));
            Assert.Equal(first, Compile("A"));
            Assert.Equal("AB", File.ReadAllText(described));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Selecting_a_shared_helper_returns_a_compile_failure()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            File.WriteAllText(Path.Combine(root.FullName, "CoreFarms.cs"),
                "public class Farm { public void ScriptMain(IScriptInterface bot) { } }");
            var failure = Assert.Throws<Compiler.Failure>(() =>
                Compiler.Compile(root.FullName, Path.Combine(root.FullName, "cache"), "CoreFarms.cs"));

            Assert.Equal("CoreFarms.cs is a shared helper.", failure.Json()["message"]!.ToString());
            Assert.Empty(failure.Diagnostics);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Options_that_could_not_be_read_are_read_again_next_time()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            var cache = Path.Combine(root.FullName, "cache");
            var ready = Path.Combine(root.FullName, "ready");
            File.WriteAllText(Path.Combine(scripts, "Flaky.cs"), $$"""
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

            var first = Compiler.Compile(scripts, cache, "Flaky.cs");
            File.WriteAllText(ready, string.Empty);
            var second = Compiler.Compile(scripts, cache, "Flaky.cs");

            Assert.Empty(first["options"]!["fields"]!.AsArray());
            Assert.Contains("The game isn't ready.", first["options"]!["unread"]!.ToString());
            Assert.Equal("Collect", second["options"]!["fields"]![0]!["key"]!.ToString());
            Assert.Null(second["options"]!["unread"]);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_script_outside_the_scripts_folder_includes_from_it_and_from_absolute_paths()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            var local = Directory.CreateDirectory(Path.Combine(root.FullName, "Mine")).FullName;
            var cache = Path.Combine(root.FullName, "cache");
            var ignored = Directory.CreateDirectory(Path.Combine(scripts, "Unrelated"));
            Directory.CreateSymbolicLink(Path.Combine(ignored.FullName, "Loop"), ignored.FullName);
            File.WriteAllText(Path.Combine(scripts, "Helper.cs"), "public static class Helper { public static int Two => 2; }");
            File.WriteAllText(Path.Combine(scripts, "Other.cs"), "//cs_include Scripts/Helper.cs\npublic static class Other { public static int Four => Helper.Two * 2; }");
            var mine = Path.Combine(local, "Mine.cs");
            File.WriteAllText(mine, "public static class Mine { public static int Three => 3; }");
            var entry = Path.Combine(local, "Gold.cs");
            File.WriteAllText(entry, $$"""
                //cs_include {{Path.Combine(scripts, "Helper.cs")}}
                //cs_include Scripts/Other.cs
                //cs_include {{mine}}
                public class Gold
                {
                    public int Seven => Other.Four + Mine.Three;

                    public void ScriptMain(IScriptInterface bot) { }
                }
                """);

            var compiled = Compiler.Compile(scripts, cache, entry);

            Assert.Equal("Gold", compiled["class"]!.ToString());
            Assert.Equal(
                [entry, mine, Path.Combine(scripts, "Helper.cs"), Path.Combine(scripts, "Other.cs")],
                compiled["sources"]!.AsObject().Select(pair => pair.Key).Order(StringComparer.Ordinal));
            Assert.True(File.Exists(compiled["assembly"]!.ToString()));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void Discovery_tracks_the_core_files_it_read_and_the_ones_it_could_not_find()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            var cache = Path.Combine(root.FullName, "cache");
            var helpers = root.CreateSubdirectory("Helpers");
            var linked = Directory.CreateSymbolicLink(Path.Combine(root.FullName, "Linked"), helpers.FullName);
            var original = Path.Combine(helpers.FullName, "Original.cs");
            var core = Path.Combine(scripts, "CoreBots.cs");
            var farms = Path.Combine(scripts, "CoreFarms.cs");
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
            File.WriteAllText(Path.Combine(scripts, "Quest.cs"), """
                //cs_include CoreBots.cs
                public class Quest
                {
                    public List<IOption> Options = [new Option<int>("Count", "Count", "", new CoreBots().Count)];
                    public void ScriptMain(IScriptInterface bot) {}
                }
                """);

            var first = Compiler.Compile(scripts, cache, "Quest.cs");
            Assert.Equal(1, first["options"]!["fields"]![0]!["default"]!.GetValue<int>());
            var sources = first["sources"]!.AsObject();
            Assert.EndsWith($"/{root.Name}/Helpers/Original.cs", sources[core]!.ToString(), StringComparison.Ordinal);
            Assert.True(sources.ContainsKey(farms));
            Assert.Null(sources[farms]);
            var hashes = first["sourceHashes"]!.AsObject();
            Assert.Equal(Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(File.ReadAllBytes(original))),
                hashes[core]!.ToString());
            Assert.False(hashes.ContainsKey(farms));

            File.WriteAllText(farms, "public partial class CoreBots { partial void Configure() { Count = 9; } }");
            var second = Compiler.Compile(scripts, cache, "Quest.cs");
            Assert.Equal(9, second["options"]!["fields"]![0]!["default"]!.GetValue<int>());
            Assert.EndsWith($"/{root.Name}/Scripts/CoreFarms.cs", second["sources"]![farms]!.ToString(), StringComparison.Ordinal);
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_compile_deletes_builds_unused_for_a_week_and_keeps_the_ones_it_uses()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            var cache = Path.Combine(root.FullName, "cache");
            File.WriteAllText(Path.Combine(scripts, "Idle.cs"), "public class Idle { public void ScriptMain(IScriptInterface bot) { } }");
            var used = Path.GetDirectoryName(Compiler.Compile(scripts, cache, "Idle.cs")["assembly"]!.ToString())!;
            var stale = Directory.CreateDirectory(Path.Combine(cache, "stale")).FullName;
            var recent = Directory.CreateDirectory(Path.Combine(cache, "recent")).FullName;
            var interrupted = Directory.CreateDirectory(Path.Combine(cache, "entry.tmp-abandoned")).FullName;
            var active = Directory.CreateDirectory(Path.Combine(cache, "entry.tmp-active")).FullName;
            Directory.SetLastWriteTimeUtc(interrupted, DateTime.UtcNow.AddMinutes(-3));
            var weekAgo = DateTime.UtcNow - TimeSpan.FromDays(8);
            Directory.SetLastWriteTimeUtc(stale, weekAgo);
            Directory.SetLastWriteTimeUtc(used, weekAgo);

            Compiler.Compile(scripts, cache, "Idle.cs");

            Assert.False(Directory.Exists(interrupted));
            Assert.True(Directory.Exists(active));
            Assert.False(Directory.Exists(stale));
            Assert.True(Directory.Exists(recent));
            Assert.True(Directory.Exists(used));
        }
        finally
        {
            root.Delete(recursive: true);
        }
    }

    [Fact]
    public void A_build_that_could_only_be_partly_deleted_is_built_again()
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-compile-");
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            var cache = Path.Combine(root.FullName, "cache");
            File.WriteAllText(Path.Combine(scripts, "Idle.cs"), "public class Idle { public void ScriptMain(IScriptInterface bot) { } }");
            File.WriteAllText(Path.Combine(scripts, "Other.cs"), "public class Other { public void ScriptMain(IScriptInterface bot) { } }");
            var idle = Path.GetDirectoryName(Compiler.Compile(scripts, cache, "Idle.cs")["assembly"]!.ToString())!;
            var locked = Directory.CreateDirectory(Path.Combine(idle, "locked")).FullName;
            File.WriteAllText(Path.Combine(locked, "kept"), string.Empty);
            File.SetUnixFileMode(locked, UnixFileMode.UserRead | UnixFileMode.UserExecute);
            Directory.SetLastWriteTimeUtc(idle, DateTime.UtcNow - TimeSpan.FromDays(8));

            Compiler.Compile(scripts, cache, "Other.cs");
            var leftover = Assert.Single(Directory.EnumerateDirectories(cache), folder => folder.Contains(".pruned-"));
            var again = Compiler.Compile(scripts, cache, "Idle.cs")["assembly"]!.ToString();
            Compiler.Compile(scripts, cache, "Other.cs");
            Assert.True(Directory.Exists(leftover));
            Unlock(root);
            Compiler.Compile(scripts, cache, "Other.cs");

            Assert.True(File.Exists(again));
            Assert.DoesNotContain(Directory.EnumerateDirectories(cache), folder => folder.Contains(".pruned-"));
        }
        finally
        {
            Unlock(root);
            root.Delete(recursive: true);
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
