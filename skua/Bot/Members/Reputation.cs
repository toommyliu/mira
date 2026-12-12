using Skua.Core.Interfaces;
using Skua.Core.Models.Factions;

namespace Mira.Skua.Bot.Members;

public sealed class Reputation(Paths paths) : IScriptFaction
{
    public List<Faction> FactionList => paths.Get<List<Faction>?>("world.myAvatar.factions") ?? [];
}
