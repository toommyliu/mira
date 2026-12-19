using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Models;

namespace Mira.Skua.Tests;

public class ScriptModelTests
{
    [Fact]
    public void Compile_errors_keep_the_source_and_version_errors_supply_update_details()
    {
        var error = new ScriptCompileException(message: "Missing type", compiledScript: "class Entry : Missing {}");
        Assert.Equal("Missing type", error.Message);
        Assert.Equal("class Entry : Missing {}", error.CompiledScript);

        ScriptCompileException failure = new ScriptVersionException(requiredVersion: "4.0", currentVersion: "3.2");
        Assert.Empty(failure.CompiledScript);
        Assert.Equal("""
            This script requires Skua 4.0 or higher.
            Your current version is 3.2.
            Please update Skua to run this script.
            """, failure.Message);
        var version = Assert.IsType<ScriptVersionException>(failure);
        Assert.Equal(("4.0", "3.2"), (version.RequiredVersion, version.CurrentVersion));
        Assert.Equal("https://github.com/auqw/Skua/releases", version.UpdateUrl);
        Assert.Equal("custom", new ScriptVersionException("4", "3", updateUrl: "custom").UpdateUrl);
    }

    [Fact]
    public void Interceptors_can_edit_or_suppress_a_message()
    {
        var message = new MessageInfo(content: "Hello");
        Assert.Equal(("Hello", true), (message.Content, message.Send));
        message.Content = "HELLO";
        message.Send = false;
        Assert.Equal("""{"Content":"HELLO","Send":false}""", JsonConvert.SerializeObject(message));
    }

    [Fact]
    public void Action_locks_expose_read_only_lowercase_json_fields()
    {
        var action = JsonConvert.DeserializeObject<GameActionLock>("""{"cd":100,"ts":1200}""");
        Assert.Equal((100L, 1200L), (action.CD, action.TS));
        Assert.True(JToken.DeepEquals(JObject.Parse("""{"cd":100,"ts":1200}"""), JObject.FromObject(action)));
    }
}
