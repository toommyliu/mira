using System.Globalization;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Auras;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

public class SubjectAuras(IFlashUtil flash, string subject, Func<string?> read)
{
    protected IFlashUtil Flash => flash;

    public List<Aura> Auras => Parse<Aura>(read());

    public List<AuraSnapshot> Snapshots => Parse<AuraSnapshot>(flash.Call("GetAuraSnapshots", subject));

    public AuraSnapshot? GetAuraSnapshot(string auraName) =>
        Snapshots.FirstOrDefault(aura => aura.Name.Equals(auraName, StringComparison.OrdinalIgnoreCase));

    public int GetAuraStacks(string auraName) => GetAuraSnapshot(auraName)?.Stacks ?? 0;

    public float GetAuraRuleStacks(string auraName) =>
        float.TryParse(flash.Call("GetAuraRuleStacks", subject, auraName), NumberStyles.Float, CultureInfo.InvariantCulture, out var stacks) ? stacks : 0;

    public Aura? GetAura(string auraName) => Auras.FirstOrDefault(aura => aura.Name.Equals(auraName, StringComparison.OrdinalIgnoreCase));

    public bool HasActiveAura(string auraName) => GetAura(auraName) is not null;

    public float GetAuraValue(string auraName) => flash.Call<float>("GetAurasValue", subject, auraName);

    public bool HasAnyActiveAura(params string[] auraNames) => flash.Call<bool>("HasAnyActiveAura", subject, string.Join(",", auraNames));

    private protected static string? AuraResult(JsonNode? response) =>
        response?["error"] is { } error ? throw new MiraException(error.GetValue<string>()) : Json.Text(response?["auras"]);

    private static List<T> Parse<T>(string? json)
    {
        if (string.IsNullOrWhiteSpace(json))
            return [];
        try
        {
            return JsonConvert.DeserializeObject<List<T>>(json) ?? [];
        }
        catch (JsonException)
        {
            return [];
        }
    }
}

public sealed class SelfAuras(IFlashUtil flash, Game game)
    : SubjectAuras(flash, "Self", () => Read(game)), IScriptSelfAuras
{
    private static string? Read(Game game)
    {
        var response = game.TryRead("skua", "selfAuras");
        return game.Calls.IsCancellationRequested ? null : AuraResult(response);
    }

    public string GetPlayerAura(string playerName) => Flash.Call("GetPlayerAura", playerName) ?? "[]";
}

public sealed class TargetAuras(IFlashUtil flash, Game game)
    : SubjectAuras(flash, "Target", () => Read(flash, game)), IScriptTargetAuras
{
    private static string? Read(IFlashUtil flash, Game game)
    {
        var response = game.Request("skua", "targetAuras");
        if (response is null)
            return null;
        var target = (Monster?)Json.Convert(response["target"], typeof(Monster));
        int id = target?.MapID ?? 0;
        return response["id"]?.GetValue<int>() == id ? AuraResult(response) : flash.Call("GetMonsterAuraByID", id);
    }

    public string GetMonsterAura(string monsterName) => Flash.Call("GetMonsterAuraByName", monsterName) ?? "[]";

    public string GetMonsterAura(int monID) => Flash.Call("GetMonsterAuraByID", monID) ?? "[]";
}
