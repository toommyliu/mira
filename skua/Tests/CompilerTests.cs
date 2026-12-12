namespace Mira.Skua.Tests;

public class CompilerTests
{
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
            var weekAgo = DateTime.UtcNow - TimeSpan.FromDays(8);
            Directory.SetLastWriteTimeUtc(stale, weekAgo);
            Directory.SetLastWriteTimeUtc(used, weekAgo);

            Compiler.Compile(scripts, cache, "Idle.cs");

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

    private static void Unlock(DirectoryInfo root)
    {
        foreach (var directory in root.EnumerateDirectories("locked", SearchOption.AllDirectories))
            File.SetUnixFileMode(directory.FullName, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
    }
}
