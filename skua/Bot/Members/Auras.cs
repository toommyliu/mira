using System.Globalization;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Auras;

namespace Mira.Skua.Bot.Members;

public class SubjectAuras(IFlashUtil flash, string subject, Func<string?> read)
{
    protected IFlashUtil Flash => flash;

    public List<Aura> Auras => Parse<Aura>(read());

    public List<AuraSnapshot> Snapshots => Parse<AuraSnapshot>(flash.Call("GetAuraSnapshots", subject));

    public AuraSnapshot? GetAuraSnapshot(string auraName) =>
        Snapshots.FirstOrDefault(aura => aura.Name.Equals(auraName, StringComparison.OrdinalIgnoreCase));

    public int GetAuraStacks(string auraName) => (int)flash.Call<double>("getAuraStacks", subject, auraName);

    public float GetAuraRuleStacks(string auraName) =>
        float.TryParse(flash.Call("GetAuraRuleStacks", subject, auraName), NumberStyles.Float, CultureInfo.InvariantCulture, out var stacks) ? stacks : 0;

    public Aura? GetAura(string auraName) => Auras.FirstOrDefault(aura => aura.Name.Equals(auraName, StringComparison.OrdinalIgnoreCase));

    public virtual bool HasActiveAura(string auraName) => flash.Call<bool>("hasActiveAura", subject, new[] { auraName });

    public float GetAuraValue(string auraName) => flash.Call<float>("GetAurasValue", subject, auraName);

    public bool HasAnyActiveAura(params string[] auraNames) =>
        flash.Call<bool>("hasActiveAura", subject, Array.ConvertAll(auraNames, name => name?.Trim()));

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
        if (game.Calls.IsCancellationRequested)
            return null;
        return response?["error"] is { } error ? throw new MiraException(error.GetValue<string>()) : Json.Text(response?["auras"]);
    }

    public override bool HasActiveAura(string auraName)
    {
        try
        {
            return base.HasActiveAura(auraName) && !game.Calls.IsCancellationRequested;
        }
        catch (Exception error) when (game.Calls.IsCancellationRequested && error is OperationCanceledException or MiraException)
        {
            return false;
        }
    }

    public string GetPlayerAura(string playerName) => Flash.Call("GetPlayerAura", playerName) ?? "[]";
}

public sealed class TargetAuras(IFlashUtil flash, Game game)
    : SubjectAuras(flash, "Target", () => Json.Text(game.Request("skua", "targetAuras"))), IScriptTargetAuras
{
    public string GetMonsterAura(string monsterName) => Flash.Call("GetMonsterAuraByName", monsterName) ?? "[]";

    public string GetMonsterAura(int monID) => Flash.Call("GetMonsterAuraByID", monID) ?? "[]";
}
