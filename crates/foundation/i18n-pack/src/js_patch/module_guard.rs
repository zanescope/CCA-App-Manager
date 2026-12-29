//! Resolve bindings on the actual program. Property names, comments and
//! parameters shadowing a loader are not CommonJS globals.
use super::*;
use oxc_ast::AstKind;
use oxc_semantic::SemanticBuilder;

const GLOBALS: [&str; 5] = ["require", "exports", "module", "__dirname", "__filename"];

fn unresolved(program: &Program<'_>) -> Option<[usize; 10]> {
    let mut counts = [0; 10];
    if !program.source_text.contains("\\u")
        && !GLOBALS.iter().any(|n| program.source_text.contains(n))
    {
        return Some(counts);
    }
    let analysis = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(program);
    if !analysis.diagnostics.is_empty() {
        return None;
    }
    let semantic = analysis.semantic;
    for (name, refs) in semantic.scoping().root_unresolved_references() {
        let Some(index) = GLOBALS.iter().position(|key| *key == name.as_str()) else {
            continue;
        };
        for id in refs {
            let reference = semantic.scoping().get_reference(*id);
            let guarded = matches!(semantic.nodes().parent_kind(reference.node_id()),AstKind::UnaryExpression(expr) if expr.operator==UnaryOperator::Typeof);
            counts[index * 2 + usize::from(guarded)] += 1;
        }
    }
    Some(counts)
}

pub(super) fn no_extra_globals(original: Option<&str>, program: &Program<'_>) -> bool {
    let Some(after) = unresolved(program) else {
        return false;
    };
    if after.iter().all(|count| *count == 0) {
        return true;
    }
    let Some(original) = original else {
        return false;
    };
    let arena = Allocator::default();
    let stock = Parser::new(&arena, original, SourceType::mjs()).parse();
    !stock.fatal_error
        && stock.diagnostics.is_empty()
        && unresolved(&stock.program)
            .is_some_and(|before| after.iter().zip(before).all(|(a, b)| *a <= b))
}

/// Match a method on a named module export, including namespace imports and
/// CommonJS destructuring. Require the receiver to refer to the same symbol.
pub fn calls_module_export(
    program: &Program<'_>,
    modules: &[&str],
    export: &str,
    method: &str,
) -> bool {
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let mut bridge = HashSet::new();
    let mut namespaces = HashSet::new();
    let symbol = |id: &IdentifierReference<'_>| {
        id.reference_id
            .get()
            .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
    };
    let imported = |value: Option<&str>| value.is_some_and(|name| modules.contains(&name));
    let require = |expr: &Expression<'_>| {
        matches!(expr.without_parentheses(),Expression::CallExpression(call)
        if matches!(&call.callee,Expression::Identifier(i) if i.name=="require" && symbol(i).is_none())
        && matches!(call.arguments.as_slice(),[Argument::StringLiteral(s)] if imported(s.value.as_str())))
    };
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::ImportDeclaration(decl) if imported(decl.source.value.as_str()) => {
                for spec in decl.specifiers.iter().flatten() {
                    match spec {
                        ImportDeclarationSpecifier::ImportSpecifier(named) if matches!(&named.imported, ModuleExportName::IdentifierName(name) if name.name==export) =>
                        {
                            bridge.extend(named.local.symbol_id.get());
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                            namespaces.extend(default.local.symbol_id.get())
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(star) => {
                            namespaces.extend(star.local.symbol_id.get())
                        }
                        _ => {}
                    }
                }
            }
            AstKind::VariableDeclarator(decl) if decl.init.as_ref().is_some_and(&require) => {
                match &decl.id {
                    BindingPattern::BindingIdentifier(id) => namespaces.extend(id.symbol_id.get()),
                    BindingPattern::ObjectPattern(obj) => {
                        for pair in &obj.properties {
                            if !pair.key.is_computed()
                                && pair
                                    .key
                                    .static_name()
                                    .is_some_and(|k| k.as_str() == Some(export))
                            {
                                if let BindingPattern::BindingIdentifier(id) = &pair.value {
                                    bridge.extend(id.symbol_id.get());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let stable = |id| !semantic.scoping().symbol_is_mutated(id);
    let is_namespace = |expr: &Expression<'_>| match expr.without_parentheses() {
        Expression::Identifier(id) => {
            symbol(id).is_some_and(|s| namespaces.contains(&s) && stable(s))
        }
        expr => require(expr),
    };
    let is_bridge = |expr: &Expression<'_>, bindings: &HashSet<_>| match expr.without_parentheses()
    {
        Expression::Identifier(id) => {
            symbol(id).map_or(id.name == export, |s| bindings.contains(&s) && stable(s))
        }
        Expression::StaticMemberExpression(member) => {
            member.property.name == export && is_namespace(&member.object)
        }
        _ => false,
    };
    // Resolve direct aliases after collecting imports. A same-spelled
    // property or a parameter in a different scope has no such symbol.
    for node in semantic.nodes().iter() {
        let AstKind::VariableDeclarator(decl) = node.kind() else {
            continue;
        };
        let (BindingPattern::BindingIdentifier(binding), Some(init)) = (&decl.id, &decl.init)
        else {
            continue;
        };
        if is_bridge(init, &bridge) {
            bridge.extend(binding.symbol_id.get());
        }
    }
    let matched = semantic.nodes().iter().any(|node| {
        let AstKind::CallExpression(call) = node.kind() else {
            return false;
        };
        let Expression::StaticMemberExpression(callee) = call.callee.without_parentheses() else {
            return false;
        };
        callee.property.name == method && is_bridge(&callee.object, &bridge)
    });
    matched
}
