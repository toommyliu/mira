using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Operations;

namespace Mira.Skua.Tests;

sealed class ApiUsage
{
    private static readonly JsonSerializerOptions Constants = new() { NumberHandling = JsonNumberHandling.AllowNamedFloatingPointLiterals };

    public sealed record Use(string Assembly, string Kind, string? Type, string Example,
        SortedDictionary<string, SortedSet<string>>? Bindings)
    {
        public SortedDictionary<string, string> Results { get; init; } = new(StringComparer.Ordinal);
        [JsonRequired] public SortedSet<string> Named { get; init; } = new(StringComparer.Ordinal);
        [JsonRequired] public SortedSet<string> Defaults { get; init; } = new(StringComparer.Ordinal);
        [JsonPropertyName("Calls"), JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public string[]? LegacyCalls { get; init; }

        public IEnumerable<string>? Locations() => LegacyCalls ?? Bindings?.Values.SelectMany(sites => sites);
    }

    [JsonRequired] public SortedDictionary<string, Use> Members { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Dynamic { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Flash { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Sources { get; init; } = new(StringComparer.Ordinal);
    [JsonInclude] public HashSet<string>? Initializers { get; private set; }

    public static bool IsFaultHandler(string signature) =>
        signature == "Mira.Skua.Bot.Faults" || signature.StartsWith("Mira.Skua.Bot.Faults.", StringComparison.Ordinal);

    public void Inspect(CSharpCompilation compilation)
    {
        Initializers ??= [];
        foreach (var tree in compilation.SyntaxTrees)
        {
            if (tree.FilePath == "<usings>")
                continue;
            Sources.Add(tree.FilePath);
            var model = compilation.GetSemanticModel(tree);
            foreach (var node in tree.GetRoot().DescendantNodes())
            {
                if (node is SimpleNameSyntax name)
                {
                    if (model.GetSymbolInfo(name).Symbol is { } symbol)
                        Record(symbol, name);
                    else if (name.Parent is MemberAccessExpressionSyntax or MemberBindingExpressionSyntax
                        && model.GetOperation(name.Parent) is IDynamicMemberReferenceOperation member
                        && (member.Parent is not IDynamicInvocationOperation parent || parent.Operation != member))
                        Dynamic.Add($"{member.MemberName} at {Location(node)}");
                    continue;
                }
                if (node is not (InvocationExpressionSyntax or BaseObjectCreationExpressionSyntax
                    or ConstructorInitializerSyntax or PrimaryConstructorBaseTypeSyntax
                    or ElementAccessExpressionSyntax or ElementBindingExpressionSyntax or ImplicitElementAccessSyntax))
                    continue;
                switch (model.GetOperation(node))
                {
                    case IInvocationOperation call:
                        Record(call.TargetMethod, node, call.Arguments);
                        break;
                    case IObjectCreationOperation { Constructor: { } constructor } creation:
                        Record(constructor, node, creation.Arguments);
                        break;
                    case IPropertyReferenceOperation indexer:
                        Record(indexer.Property, node, indexer.Arguments);
                        break;
                    case IDynamicInvocationOperation invocation:
                        var target = (invocation.Operation as IDynamicMemberReferenceOperation)?.MemberName;
                        Dynamic.Add($"{target ?? "invoke"}({invocation.Arguments.Length}) at {Location(node)}");
                        break;
                    case IDynamicObjectCreationOperation creation:
                        Dynamic.Add($"new {creation.Type}({creation.Arguments.Length}) at {Location(node)}");
                        break;
                    case IDynamicIndexerAccessOperation:
                        Dynamic.Add($"[] at {Location(node)}");
                        break;
                }
            }
        }
    }

    private void Record(ISymbol symbol, SyntaxNode node, IEnumerable<IArgumentOperation>? arguments = null)
    {
        if (symbol is not (INamedTypeSymbol or IMethodSymbol or IPropertySymbol or IFieldSymbol or IEventSymbol)
            || symbol.ContainingAssembly?.Name is not { } assembly || !RunContext.Private.Contains(assembly))
            return;
        if (symbol is IMethodSymbol reduced && reduced.GetConstructedReducedFrom() is { } extension)
            symbol = extension;
        var key = symbol.ToDisplayString();
        if (IsFaultHandler(key))
            return;
        var type = symbol switch
        {
            IMethodSymbol method => method.ReturnType,
            IPropertySymbol property => property.Type,
            IFieldSymbol field => field.Type,
            IEventSymbol handler => handler.Type,
            _ => null,
        };
        if (!Members.TryGetValue(key, out var use))
            Members[key] = use = new Use(assembly, symbol.Kind.ToString(), type?.ToDisplayString(), Location(node),
                new(StringComparer.Ordinal));
        if (type is null)
            return;
        var declaration = symbol.OriginalDefinition.GetDocumentationCommentId() ?? symbol.OriginalDefinition.ToDisplayString();
        if (!use.Results.ContainsKey(declaration))
            use.Results.Add(declaration, type.ToDisplayString());
        if (arguments is null)
            return;

        var parameters = new List<string>();
        foreach (var argument in arguments)
        {
            if (argument.Parameter is not { } parameter)
                continue;
            var label = parameter.Name;
            if (argument.ArgumentKind == ArgumentKind.DefaultValue)
            {
                var constant = argument.Value.ConstantValue;
                if (!constant.HasValue && argument.Value is IConversionOperation conversion)
                    constant = conversion.Operand.ConstantValue;
                var value = constant.HasValue ? JsonSerializer.Serialize(constant.Value, Constants) : $"default({parameter.Type})";
                label = $"{parameter.Name}={value}";
                if (parameter.HasExplicitDefaultValue)
                    use.Defaults.Add(label);
            }
            if (argument.Syntax is ArgumentSyntax { NameColon: not null })
                use.Named.Add(parameter.Name);
            else
                parameters.Add($"{parameter.Ordinal}:{label}");
            if (parameter.Ordinal == 0 && symbol.ContainingType.Name == "IFlashUtil")
                Flash.Add($"{symbol.Name} {argument.Value.ConstantValue.Value as string ?? "<computed>"} at {Location(node)}");
        }
        var binding = $"{declaration} [{string.Join(", ", parameters)}]";
        if (!use.Bindings!.TryGetValue(binding, out var calls))
            use.Bindings[binding] = calls = new(StringComparer.Ordinal);
        // Chained calls can share their starting position.
        var location = Location(node, end: true);
        calls.Add(location);
        if (node is ConstructorInitializerSyntax or PrimaryConstructorBaseTypeSyntax or ImplicitElementAccessSyntax)
            Initializers!.Add(location);
    }

    private static string Location(SyntaxNode node, bool end = false)
    {
        var span = node.GetLocation().GetLineSpan();
        var position = end ? span.EndLinePosition : span.StartLinePosition;
        return $"{span.Path}:{position.Line + 1}:{position.Character + 1}";
    }
}
