use oxc::{
    allocator::{Allocator, CloneIn, TakeIn},
    ast::{
        ast::{Expression, Function, Program, Statement, YieldExpression},
        builder::AstBuilder,
    },
    ast_visit::{VisitMut, walk_mut},
    parser::Parser,
    semantic::{ScopeFlags, Scoping},
    span::{SPAN, SourceType, Span},
};

struct Template<'a> {
    name: String,
    block: Statement<'a>,
    guard: Expression<'a>,
}

struct PreserveThrows<'a, 's> {
    allocator: &'a Allocator,
    scoping: &'s Scoping,
    templates: Vec<Template<'a>>,
    depth: usize,
    synchronous: bool,
    yields: usize,
    rewritten: bool,
}

pub(super) fn preserve_throws<'a>(
    program: &mut Program<'a>,
    allocator: &'a Allocator,
    scoping: &Scoping,
) -> bool {
    let mut visitor = PreserveThrows {
        allocator,
        scoping,
        templates: Vec::new(),
        depth: 0,
        synchronous: false,
        yields: 0,
        rewritten: false,
    };
    visitor.visit_program(program);
    visitor.rewritten
}

impl<'a> PreserveThrows<'a, '_> {
    fn template(&mut self, level: usize) -> &Template<'a> {
        while self.templates.len() <= level {
            let mut name = format!("__pending{}", self.templates.len());
            while self.scoping.symbol_names().any(|symbol| symbol == name)
                || self
                    .scoping
                    .root_unresolved_references()
                    .contains_key(name.as_str())
            {
                name.push('_');
            }
            let previous = self.templates.last().map_or("null", |t| t.name.as_str());
            let source = self.allocator.alloc_str(&format!(
                r#"
                {{
                    let {name} = {previous};
                    try {{}} catch (error) {{
                        {name} = {{ error }};
                        throw error;
                    }} finally {{}}
                }}
                import.meta.preserveThrow({name});
            "#
            ));
            let mut program = Parser::new(self.allocator, source, SourceType::mjs())
                .parse()
                .program;
            struct Synthetic;
            impl VisitMut<'_> for Synthetic {
                fn visit_span(&mut self, span: &mut Span) {
                    *span = SPAN;
                }
            }
            Synthetic.visit_program(&mut program);
            let Statement::ExpressionStatement(call) = program.body.remove(1) else {
                unreachable!()
            };
            self.templates.push(Template {
                name,
                block: program.body.remove(0),
                guard: call.unbox().expression,
            });
        }
        &self.templates[level]
    }
}

impl<'a> VisitMut<'a> for PreserveThrows<'a, '_> {
    fn visit_function(&mut self, function: &mut Function<'a>, flags: ScopeFlags) {
        let outer = (self.depth, self.yields, self.synchronous);
        self.depth = 0;
        self.synchronous = function.generator && !function.r#async;
        walk_mut::walk_function(self, function, flags);
        (self.depth, self.yields, self.synchronous) = outer;
    }

    fn visit_yield_expression(&mut self, expression: &mut YieldExpression<'a>) {
        walk_mut::walk_yield_expression(self, expression);
        if !self.synchronous || self.depth == 0 {
            return;
        }
        self.yields += 1;
        let allocator = self.allocator;
        let builder = AstBuilder::new(allocator);
        let mut guard = self.template(self.depth - 1).guard.clone_in(allocator);
        let Expression::CallExpression(call) = &mut guard else {
            unreachable!()
        };
        let value = expression
            .argument
            .take()
            .unwrap_or_else(|| Expression::new_void_0(SPAN, &builder));
        call.arguments
            .push(Expression::new_boolean_literal(SPAN, expression.delegate, &builder).into());
        call.arguments.push(value.into());
        expression.delegate = true;
        expression.argument = Some(guard);
    }

    fn visit_statement(&mut self, statement: &mut Statement<'a>) {
        let Statement::TryStatement(original) = statement else {
            return walk_mut::walk_statement(self, statement);
        };
        self.visit_block_statement(&mut original.block);
        if let Some(handler) = &mut original.handler {
            self.visit_catch_clause(handler);
        }
        let Some(mut finalizer) = original.finalizer.take() else {
            return;
        };
        let before = self.yields;
        self.depth += 1;
        self.visit_block_statement(&mut finalizer);
        self.depth -= 1;
        if self.yields == before {
            original.finalizer = Some(finalizer);
            return;
        }
        let mut wrapper = self.templates[self.depth].block.clone_in(self.allocator);
        let Statement::BlockStatement(block) = &mut wrapper else {
            unreachable!()
        };
        let Statement::TryStatement(guard) = &mut block.body[1] else {
            unreachable!()
        };
        guard.finalizer = Some(finalizer);
        if original.handler.is_some() {
            guard.block.body.push(statement.take_in(&self.allocator));
        } else {
            std::mem::swap(&mut guard.block, &mut original.block);
        }
        *statement = wrapper;
        self.rewritten = true;
    }
}
