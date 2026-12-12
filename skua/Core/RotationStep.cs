using System.Globalization;
using Skua.Core.Models.Skills;

namespace Skua.Core.Skills;

internal sealed record RotationStep(int Skill, bool Skip, bool Any, RotationStep.Rule[] Rules)
{
    internal abstract record Rule;
    internal sealed record Wait(int Milliseconds) : Rule;
    internal enum Stat { Health, Mana, PartyHealth }
    internal sealed record Threshold(Stat Stat, bool Greater, int Value, bool Percent) : Rule
    {
        public bool Matches(int current, int maximum)
        {
            if (Percent && maximum == 0)
                return false;
            var amount = Percent ? (int)((double)current / maximum * 100) : current;
            return Greater ? amount >= Value : amount <= Value;
        }
    }

    internal sealed record Aura(string Name, bool Target, bool Greater, float Stacks);
    internal sealed record AuraGroup(bool Any, Aura[] Checks) : Rule;

    public static RotationStep Parse(string step)
    {
        var text = step[1..].ToLowerInvariant();
        var skip = text.EndsWith('s');
        var reader = new RuleReader(text);
        return new(step[0] - '0', skip, SkillRuleText.HasOr(text), reader.Read());
    }

    private ref struct RuleReader(ReadOnlySpan<char> text)
    {
        private ReadOnlySpan<char> rest = text;

        public Rule[] Read()
        {
            List<Rule> rules = [];
            List<Aura> group = [];
            var any = false;
            while (!rest.IsEmpty)
            {
                var token = rest[0];
                rest = rest[1..];
                if (token == 'm' && Take("a"))
                {
                    if (ReadAura(multi: true) is { } aura)
                        group.Add(aura);
                    if (Take(":"))
                        any = true;
                    else if (Take("&"))
                        any = false;
                }
                else if (token == 'a')
                {
                    if (ReadAura(multi: false) is { } aura)
                        rules.Add(new AuraGroup(false, [aura]));
                }
                else if (token == 'w')
                {
                    if (ReadDigits() is { Length: > 0 } delay)
                        rules.Add(new Wait(int.Parse(delay, CultureInfo.InvariantCulture)));
                }
                else
                {
                    Stat? stat = token switch
                    {
                        'p' when Take("h") => Stat.PartyHealth,
                        'h' => Stat.Health,
                        'm' => Stat.Mana,
                        _ => null,
                    };
                    if (stat is null)
                        continue;

                    var greater = ReadComparison();
                    if (ReadDigits() is { Length: > 0 } value)
                        rules.Add(new Threshold(stat.Value, greater, int.Parse(value, CultureInfo.InvariantCulture), !Take("#")));
                }
            }
            if (group.Count > 0)
                rules.Add(new AuraGroup(any, group.ToArray()));
            return rules.ToArray();
        }

        private Aura? ReadAura(bool multi)
        {
            var greater = ReadComparison();
            var name = multi && rest is not ['"', ..] ? "" : ReadName();

            rest = rest.TrimStart();
            var number = rest;
            while (!rest.IsEmpty && (char.IsAsciiDigit(rest[0]) || rest[0] == '.'))
                rest = rest[1..];
            float.TryParse(number[..(number.Length - rest.Length)], NumberStyles.AllowDecimalPoint,
                CultureInfo.InvariantCulture, out var stacks);

            rest = rest.TrimStart();
            var selector = rest;
            while (!rest.IsEmpty && char.IsLetter(rest[0]))
                rest = rest[1..];
            var target = selector[..(selector.Length - rest.Length)].Contains("target", StringComparison.Ordinal);
            rest = rest.TrimStart();
            return name.Length == 0 ? null : new(name, target, greater, stacks);
        }

        private string ReadName()
        {
            var quoted = Take("\"");
            var start = rest;
            while (!rest.IsEmpty)
            {
                if (quoted)
                {
                    if (Take("\\\""))
                        continue;
                    if (rest[0] == '"')
                        break;
                }
                else if (char.IsWhiteSpace(rest[0]) || char.IsAsciiDigit(rest[0]) || rest[0] == '.')
                    break;

                rest = rest[1..];
            }
            var name = start[..(start.Length - rest.Length)].Trim().ToString();
            if (quoted)
                Take("\"");
            return name.Replace("\\\"", "\"");
        }

        private bool ReadComparison()
        {
            if (Take(">"))
                return true;
            Take("<");
            return false;
        }

        private ReadOnlySpan<char> ReadDigits()
        {
            var start = rest;
            while (!rest.IsEmpty && char.IsAsciiDigit(rest[0]))
                rest = rest[1..];
            return start[..(start.Length - rest.Length)];
        }

        private bool Take(string prefix)
        {
            if (!rest.StartsWith(prefix))
                return false;
            rest = rest[prefix.Length..];
            return true;
        }
    }
}
