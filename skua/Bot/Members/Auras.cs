using System.Globalization;
using Mira.Skua.Protocol;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models.Auras;

namespace Mira.Skua.Bot.Members;

public class SubjectAuras(Game game, string subject, Func<string?> read)
{
    protected Game Game => game;

    public List<Aura> Auras => Parse<Aura>(read());

    public List<AuraSnapshot> Snapshots => Parse<AuraSnapshot>(game.Send<string>(Request.CallbackGetAuraSnapshots(subject)));

    public AuraSnapshot? GetAuraSnapshot(string auraName) =>
        Snapshots.FirstOrDefault(aura => aura.Name.Equals(auraName, StringComparison.OrdinalIgnoreCase));

    public int GetAuraStacks(string auraName) => (int)game.Send<double>(Request.CallbackGetAuraStacks(subject, auraName));

    public float GetAuraRuleStacks(string auraName) =>
        float.TryParse(game.Send<string>(Request.CallbackGetAuraRuleStacks(subject, auraName)), NumberStyles.Float, CultureInfo.InvariantCulture, out var stacks) ? stacks : 0;

    public Aura? GetAura(string auraName) => Auras.FirstOrDefault(aura => aura.Name.Equals(auraName, StringComparison.OrdinalIgnoreCase));

    public virtual bool HasActiveAura(string auraName) => game.Send<bool>(Request.CallbackHasActiveAura(subject, [auraName]));

    public float GetAuraValue(string auraName) => game.Send<float>(Request.CallbackGetAurasValue(subject, auraName));

    public bool HasAnyActiveAura(params string[] auraNames) =>
        game.Send<bool>(Request.CallbackHasActiveAura(subject, Array.ConvertAll(auraNames, name => name?.Trim())));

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

public sealed class SelfAuras(Game game)
    : SubjectAuras(game, "Self", () => Read(game)), IScriptSelfAuras
{
    private static string? Read(Game game)
    {
        var response = game.TryRead(Request.SkuaSelfAuras());
        if (game.Calls.IsCancellationRequested)
            return null;
        return response?["error"] is { } error ? throw new MiraException(error.GetValue<string>()) : Json.Text(response?["auras"]);
    }

    public override bool HasActiveAura(string auraName)
    {
        try
        {
            return base.HasActiveAura(auraName) && !Game.Calls.IsCancellationRequested;
        }
        catch (Exception error) when (Game.Calls.IsCancellationRequested && error is OperationCanceledException or MiraException)
        {
            return false;
        }
    }

    public string GetPlayerAura(string playerName) => Game.Send<string>(Request.CallbackGetPlayerAura(playerName)) ?? "[]";
}

public sealed class TargetAuras(Game game)
    : SubjectAuras(game, "Target", () => Json.Text(game.Send(Request.SkuaTargetAuras()))), IScriptTargetAuras
{
    public string GetMonsterAura(string monsterName) => Game.Send<string>(Request.CallbackGetMonsterAuraByName(monsterName)) ?? "[]";

    public string GetMonsterAura(int monID) => Game.Send<string>(Request.CallbackGetMonsterAuraByID(monID)) ?? "[]";
}
