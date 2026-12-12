using Mira.Skua.Protocol;
using Newtonsoft.Json.Linq;

namespace Mira.Skua.Tests;

[Collection<ScriptEnvironment>]
public class ScriptInfoTests
{
    private const string AbcHash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    [Fact]
    public void A_script_can_read_the_catalog_and_serialize_its_local_status()
    {
        var logs = Run("""
            var info = JsonConvert.DeserializeObject<ScriptInfo>(@"{
                'name':'Hunt', 'description':'Find gems', 'tags':['mine'], 'path':'Tools/Gems.cs',
                'size':3, 'sha256':'ABC', 'creationDate':'2025-01-01T00:00:00Z',
                'fileName':'Gems.cs', 'downloadUrl':'https://example.org/Gems.cs'
            }");
            bot.Log(info.ToString());
            bot.Log(JsonConvert.SerializeObject(info));
            """);
        Assert.Equal("Gems.cs", logs[0]);
        var json = JObject.Parse(logs[1]);
        Assert.Equal("Hunt", (string?)json["name"]);
        Assert.Equal("Find gems", (string?)json["description"]);
        Assert.Equal("mine", (string?)json["tags"]![0]);
        Assert.Equal("Tools/Gems.cs", (string?)json["path"]);
        Assert.Equal(3, (int)json["size"]!);
        Assert.Equal("ABC", (string?)json["sha256"]);
        Assert.Equal(new DateTime(2025, 1, 1, 0, 0, 0, DateTimeKind.Utc), (DateTime)json["creationDate"]!);
        Assert.Equal("Gems.cs", (string?)json["fileName"]);
        Assert.Equal("https://example.org/Gems.cs", (string?)json["downloadUrl"]);
        Assert.Equal("Scripts/Tools/", (string?)json["RelativePath"]);
        Assert.EndsWith("/Scripts/Tools/Gems.cs", (string?)json["LocalFile"]);
        Assert.Equal(json["LocalFile"], json["ManagerLocalFile"]);
        Assert.False((bool)json["Downloaded"]!);
        Assert.Equal(0, (int)json["LocalSize"]!);
        Assert.Equal(JTokenType.Null, json["LocalSha256"]!.Type);
        Assert.False((bool)json["Outdated"]!);
    }

    [Fact]
    public void A_digest_tracks_file_size_and_write_time_until_explicitly_invalidated()
    {
        var logs = Run($$"""
            var info = new ScriptInfo { FilePath = "sample", Size = 3, Sha256 = "{{AbcHash}}".ToUpperInvariant() };
            var stamp = new DateTime(2025, 1, 1, 0, 0, 0, DateTimeKind.Utc);
            void Write(string text, int day = 0)
            {
                File.WriteAllText(info.LocalFile, text);
                File.SetLastWriteTimeUtc(info.LocalFile, stamp.AddDays(day));
            }

            Write("abc");
            bot.Log($"{info.LocalSha256} {info.Outdated}");
            Write("xyz");
            bot.Log(info.LocalSha256);
            info.InvalidateLocalHash();
            bot.Log(info.Outdated.ToString());
            Write("abc", 1);
            bot.Log(info.Outdated.ToString());
            Write("abcd", 1);
            bot.Log($"{info.LocalSize} {info.Outdated} {info.LocalSha256 != info.Sha256.ToLowerInvariant()}");
            """);
        Assert.Equal([$"{AbcHash} False", AbcHash, "True", "False", "4 True True"], logs);
    }

    [Fact]
    public void A_locked_file_can_still_be_checked_by_size_and_retried_after_unlocking()
    {
        var logs = Run("""
            var info = new ScriptInfo { FilePath = "sample", Size = 3 };
            File.WriteAllText(info.LocalFile, "abc");
            using (File.Open(info.LocalFile, FileMode.Open, FileAccess.ReadWrite, FileShare.None))
            {
                bot.Log($"{info.Downloaded} {info.Outdated}");
                info.Size = 2;
                bot.Log(info.Outdated.ToString());
                info.Size = 3;
                info.Sha256 = " ";
                bot.Log($"{info.LocalSha256 == null} {info.Outdated}");
            }
            bot.Log(info.LocalSha256);
            """);
        Assert.Equal(["True False", "True", "True True", AbcHash], logs);
    }

    [Fact]
    public void Relative_paths_ignore_case_only_when_the_name_is_the_entire_path()
    {
        var logs = Run("""
            var info = new ScriptInfo();
            bot.Log($"{info.RelativePath} {info.LocalSha256 == null}");
            try { bot.Log(info.LocalFile); }
            catch (ArgumentNullException e) { bot.Log(e.ParamName); }
            info.FilePath = "test.cs/Test.cs";
            try { bot.Log(info.RelativePath); }
            catch (ArgumentNullException e) { bot.Log(e.ParamName); }
            info.FileName = "Test.cs";
            bot.Log(info.RelativePath);
            info.FilePath = "test.cs";
            bot.Log(info.RelativePath);
            info.FileName = info.FilePath = "";
            bot.Log(info.RelativePath);
            """);
        Assert.Equal(["Scripts/ True", "path2", "oldValue", "Scripts/test.cs/", "Scripts/", "Scripts/"], logs);
    }

    [Fact]
    public void A_filename_without_a_path_is_invalid()
    {
        var logs = Run("""
            var info = new ScriptInfo { FileName = "Test.cs" };
            try { bot.Log(info.RelativePath); }
            catch (NullReferenceException) { bot.Log("missing path"); }
            """);
        Assert.Equal(["missing path"], logs);
    }

    private static string[] Run(string body)
    {
        const string variable = "MIRA_SKUA_DIR";
        var previous = Environment.GetEnvironmentVariable(variable);
        var root = Directory.CreateTempSubdirectory("mira-skua-catalog-");
        var context = new RunContext("catalog", null);
        try
        {
            Environment.SetEnvironmentVariable(variable, root.FullName);
            var scripts = root.CreateSubdirectory("Scripts").FullName;
            File.WriteAllText(Path.Combine(scripts, "Catalog.cs"), $$"""
                using Skua.Core.Models.GitHub;
                public class Catalog
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        {{body}}
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Catalog.cs");
            var start = new Start(1, compiled["assembly"]!.ToString(), null, "Catalog", "Catalog.cs", "{}"u8.ToArray());
            var game = new Offline();
            Assert.Equal(Outcome.Completed, context.Runner().Run(start, game));
            return game.Logs.Select(log => log.Text).ToArray();
        }
        finally
        {
            context.Unload();
            Environment.SetEnvironmentVariable(variable, previous);
            root.Delete(recursive: true);
        }
    }
}
