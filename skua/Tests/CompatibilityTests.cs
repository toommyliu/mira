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
