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

    public sealed record Use(string Assembly, string Kind, string Example)
    {
        [JsonRequired] public SortedDictionary<string, SortedSet<string>> Bindings { get; init; } = new(StringComparer.Ordinal);
        [JsonRequired] public SortedDictionary<string, string> Results { get; init; } = new(StringComparer.Ordinal);
        [JsonRequired] public SortedSet<string> Named { get; init; } = new(StringComparer.Ordinal);
        [JsonRequired] public SortedSet<string> Defaults { get; init; } = new(StringComparer.Ordinal);

        public IEnumerable<string> Locations() => Bindings.Values.SelectMany(sites => sites);
    }

    [JsonRequired] public SortedDictionary<string, Use> Members { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Dynamic { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Flash { get; init; } = new(StringComparer.Ordinal);
    public SortedSet<string> Sources { get; init; } = new(StringComparer.Ordinal);

    private static bool IsRunnerHelper(string signature) =>
        signature is "Mira.Skua.Bot.Faults" or "Mira.Skua.Bot.Json" or "Skua.Core.Utils.ProcessLaunch"
        || signature.StartsWith("Mira.Skua.Bot.Faults.", StringComparison.Ordinal)
        || signature.StartsWith("Mira.Skua.Bot.Json.", StringComparison.Ordinal)
        || signature.StartsWith("Skua.Core.Utils.ProcessLaunch.", StringComparison.Ordinal);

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
                var operation = node switch
                {
                    TypeDeclarationSyntax type when type.BaseList is not null || type.Modifiers.Any(SyntaxKind.PartialKeyword)
                        => ImplicitConstructorBody(model, type),
                    InitializerExpressionSyntax initializer when initializer.IsKind(SyntaxKind.CollectionInitializerExpression)
                        => model.GetOperation(node),
                    InvocationExpressionSyntax or BaseObjectCreationExpressionSyntax
                        or ConstructorDeclarationSyntax { Initializer: null } or AttributeSyntax
                        or ConstructorInitializerSyntax or PrimaryConstructorBaseTypeSyntax
                        or ElementAccessExpressionSyntax or ElementBindingExpressionSyntax or ImplicitElementAccessSyntax
                        => model.GetOperation(node),
                    _ => null,
                };
                switch (operation)
                {
                    case IConstructorBodyOperation
                    { Initializer: IExpressionStatementOperation { Operation: IInvocationOperation call } }:
                        Record(call.TargetMethod, node, call.Arguments);
                        break;
                    case IAttributeOperation { Operation: IObjectCreationOperation { Constructor: { } constructor } creation }:
                        Record(constructor, node, creation.Arguments);
                        break;
                    case IObjectOrCollectionInitializerOperation initializer:
                        foreach (var add in initializer.Initializers.OfType<IInvocationOperation>())
                            Record(add.TargetMethod, add.Syntax, add.Arguments);
                        break;
                    case IInvocationOperation call:
                        RecordInvocation(call, node, compilation);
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

    private void RecordInvocation(IInvocationOperation call, SyntaxNode node, CSharpCompilation compilation)
    {
        var method = call.TargetMethod;
        if (method is { Name: "DeserializeObject", IsGenericMethod: true }
            && method.ContainingType.ToDisplayString() == "Mira.Skua.Bot.Json")
        {
            // A whole-file read replaces both the JsonConvert type and its method.
            var type = compilation.GetTypeByMetadataName("Newtonsoft.Json.JsonConvert")!;
            Record(type, node);
            method = type.GetMembers(method.Name).OfType<IMethodSymbol>()
                .Single(m => m.IsGenericMethod && m.Parameters.Length == 1)
                .Construct(method.TypeArguments, method.TypeArgumentNullableAnnotations);
        }
        Record(method, node, call.Arguments);
    }

    private static IOperation? ImplicitConstructorBody(SemanticModel model, TypeDeclarationSyntax type)
    {
        if (type.BaseList?.Types.FirstOrDefault() is PrimaryConstructorBaseTypeSyntax
            || model.GetDeclaredSymbol(type) is not
            { TypeKind: TypeKind.Class, BaseType.ContainingAssembly.Name: { } assembly } symbol
            || !RunContext.Private.Contains(assembly))
            return null;
        if (type.ParameterList is null)
        {
            if (!symbol.InstanceConstructors.Any(c => c.IsImplicitlyDeclared && c.Parameters.IsEmpty))
                return null;
            var first = symbol.Locations.OrderBy(l => l.SourceTree?.FilePath, StringComparer.Ordinal)
                .ThenBy(l => l.SourceSpan.Start).First();
            if (!first.Equals(type.Identifier.GetLocation()))
                return null;
        }

        // Roslyn exposes no body for a synthesized constructor. Leave the initializer
        // implicit in the inspection copy so caller-info arguments keep their defaults.
        var marker = new SyntaxAnnotation();
        var constructor = SyntaxFactory.ConstructorDeclaration(type.Identifier).WithBody(SyntaxFactory.Block())
            .WithAdditionalAnnotations(marker);
        var tree = model.SyntaxTree;
        var root = tree.GetRoot().ReplaceNode(type, type.WithParameterList(null).AddMembers(constructor));
        var copy = tree.WithRootAndOptions(root, tree.Options);
        var inspection = model.Compilation.ReplaceSyntaxTree(tree, copy).GetSemanticModel(copy);
        return inspection.GetOperation(copy.GetRoot().GetAnnotatedNodes(marker).Single());
    }

    private void Record(ISymbol symbol, SyntaxNode node, IEnumerable<IArgumentOperation>? arguments = null)
    {
        if (symbol is not (INamedTypeSymbol or IMethodSymbol or IPropertySymbol or IFieldSymbol or IEventSymbol)
            || symbol.ContainingAssembly?.Name is not { } assembly || !RunContext.Private.Contains(assembly))
            return;
        if (symbol is IMethodSymbol reduced && reduced.GetConstructedReducedFrom() is { } extension)
            symbol = extension;
        var key = symbol.ToDisplayString();
        if (IsRunnerHelper(key))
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
            Members[key] = use = new Use(assembly, symbol.Kind.ToString(), Location(node));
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
            if (argument.Syntax is ArgumentSyntax { NameColon: not null } or AttributeArgumentSyntax { NameColon: not null })
                use.Named.Add(parameter.Name);
            else
                parameters.Add($"{parameter.Ordinal}:{label}");
            if (parameter.Ordinal == 0 && symbol.ContainingType.Name == "IFlashUtil")
                Flash.Add($"{symbol.Name} {argument.Value.ConstantValue.Value as string ?? "<computed>"} at {Location(node)}");
        }
        var binding = $"{declaration} [{string.Join(", ", parameters)}]";
        if (!use.Bindings.TryGetValue(binding, out var calls))
            use.Bindings[binding] = calls = new(StringComparer.Ordinal);
        // Chained calls can share their starting position.
        calls.Add(Location(node, end: true));
    }

    private static string Location(SyntaxNode node, bool end = false)
    {
        var location = node switch
        {
            TypeDeclarationSyntax type => type.Identifier.GetLocation(),
            ConstructorDeclarationSyntax constructor => constructor.Identifier.GetLocation(),
            _ => node.GetLocation(),
        };
        var span = location.GetLineSpan();
        var position = end ? span.EndLinePosition : span.StartLinePosition;
        return $"{span.Path}:{position.Line + 1}:{position.Character + 1}";
    }
}
