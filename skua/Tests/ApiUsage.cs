using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Operations;

namespace Mira.Skua.Tests;

sealed class ApiUsage
{
    public sealed record Use(string Assembly, string Kind, string? Type, string Example)
    {
        [JsonRequired] public SortedSet<string> Named { get; init; } = new(StringComparer.Ordinal);
        [JsonRequired] public SortedSet<string> Defaults { get; init; } = new(StringComparer.Ordinal);
        public SortedSet<string> Calls { get; init; } = new(StringComparer.Ordinal);
    }

    [JsonRequired] public SortedDictionary<string, Use> Members { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Dynamic { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Flash { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Sources { get; init; } = new(StringComparer.Ordinal);

    public static bool IsFaultHandler(string signature) =>
        signature == "Mira.Skua.Bot.Faults" || signature.StartsWith("Mira.Skua.Bot.Faults.", StringComparison.Ordinal);

    public void Inspect(CSharpCompilation compilation)
    {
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
                    or ElementAccessExpressionSyntax or ElementBindingExpressionSyntax))
                    continue;
                switch (model.GetOperation(node))
                {
                    case IInvocationOperation call:
                        Call(call.TargetMethod, call.Arguments, node);
                        break;
                    case IObjectCreationOperation { Constructor: { } constructor } creation:
                        Call(constructor, creation.Arguments, node);
                        break;
                    case IPropertyReferenceOperation indexer:
                        Call(indexer.Property, indexer.Arguments, node);
                        break;
                    case IDynamicInvocationOperation invocation:
                        var target = (invocation.Operation as IDynamicMemberReferenceOperation)?.MemberName;
                        Dynamic.Add($"{target ?? "invoke"}({invocation.Arguments.Length}) at {Location(node)}");
                        break;
                    case IDynamicIndexerAccessOperation:
                        Dynamic.Add($"[] at {Location(node)}");
                        break;
                }
            }
        }
    }

    private void Call(ISymbol symbol, IEnumerable<IArgumentOperation> arguments, SyntaxNode node)
    {
        if (Record(symbol, node) is not { } use)
            return;
        // Chained calls can share their starting position.
        use.Calls.Add(Location(node, end: true));
        foreach (var argument in arguments)
        {
            if (argument.Parameter is not { } parameter)
                continue;
            if (argument.Syntax is ArgumentSyntax { NameColon: not null })
                use.Named.Add(parameter.Name);
            if (argument.ArgumentKind == ArgumentKind.DefaultValue && parameter.HasExplicitDefaultValue)
            {
                var constant = argument.Value.ConstantValue;
                if (!constant.HasValue && argument.Value is IConversionOperation conversion)
                    constant = conversion.Operand.ConstantValue;
                var value = constant.HasValue ? JsonSerializer.Serialize(constant.Value) : $"default({parameter.Type})";
                use.Defaults.Add($"{parameter.Name}={value}");
            }
            if (parameter.Ordinal == 0 && symbol.ContainingType.Name == "IFlashUtil")
                Flash.Add($"{symbol.Name} {argument.Value.ConstantValue.Value as string ?? "<computed>"} at {Location(node)}");
        }
    }

    private Use? Record(ISymbol symbol, SyntaxNode node)
    {
        if (symbol is not (INamedTypeSymbol or IMethodSymbol or IPropertySymbol or IFieldSymbol or IEventSymbol)
            || symbol.ContainingAssembly?.Name is not { } assembly || !RunContext.Private.Contains(assembly))
            return null;
        if (symbol is IMethodSymbol reduced && reduced.GetConstructedReducedFrom() is { } extension)
            symbol = extension;
        var key = symbol.ToDisplayString();
        if (IsFaultHandler(key))
            return null;
        if (Members.TryGetValue(key, out var use))
            return use;
        var type = symbol switch
        {
            IMethodSymbol method => method.ReturnType,
            IPropertySymbol property => property.Type,
            IFieldSymbol field => field.Type,
            IEventSymbol handler => handler.Type,
            _ => null,
        };
        return Members[key] = new Use(assembly, symbol.Kind.ToString(), type?.ToDisplayString(), Location(node));
    }

    private static string Location(SyntaxNode node, bool end = false)
    {
        var span = node.GetLocation().GetLineSpan();
        var position = end ? span.EndLinePosition : span.StartLinePosition;
        return $"{span.Path}:{position.Line + 1}:{position.Character + 1}";
    }
}
