use oxc::{
    allocator::{Allocator, CloneIn, TakeIn},
    ast::ast::{Function, Statement, YieldExpression},
    ast_visit::{VisitMut, walk_mut},
    parser::Parser,
    semantic::{ScopeFlags, Scoping},
    span::{SPAN, SourceType, Span},
};

pub(super) struct PreserveThrows<'a> {
    allocator: &'a Allocator,
    template: Statement<'a>,
    yields: usize,
}

impl<'a> PreserveThrows<'a> {
    pub(super) fn new(allocator: &'a Allocator, scoping: &Scoping) -> Self {
        const WRAPPER: &str = r#"{
            let pending;
            try {} catch (error) {
                pending = import.meta.preserveThrow(error);
                throw error;
            } finally {
                try {} finally { pending?.(); }
            }
        }"#;
        let mut name = String::from("__pending");
        while scoping.symbol_names().any(|symbol| symbol == name)
            || scoping
                .root_unresolved_references()
                .contains_key(name.as_str())
        {
            name.push('_');
        }
        let source = allocator.alloc_str(&WRAPPER.replace("pending", &name));
        let mut template = Parser::new(allocator, source, SourceType::mjs())
            .parse()
            .program
            .body
            .remove(0);
        struct Synthetic;
        impl VisitMut<'_> for Synthetic {
            fn visit_span(&mut self, span: &mut Span) {
                *span = SPAN;
            }
        }
        Synthetic.visit_statement(&mut template);
        Self {
            allocator,
            template,
            yields: 0,
        }
    }
}

impl<'a> VisitMut<'a> for PreserveThrows<'a> {
    fn visit_function(&mut self, function: &mut Function<'a>, flags: ScopeFlags) {
        let outer = self.yields;
        walk_mut::walk_function(self, function, flags);
        self.yields = outer;
    }

    fn visit_yield_expression(&mut self, expression: &mut YieldExpression<'a>) {
        self.yields += 1;
        walk_mut::walk_yield_expression(self, expression);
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
        self.visit_block_statement(&mut finalizer);
        if self.yields == before {
            original.finalizer = Some(finalizer);
            return;
        }

        let mut wrapper = self.template.clone_in(self.allocator);
        let Statement::BlockStatement(block) = &mut wrapper else {
            unreachable!()
        };
        let Statement::TryStatement(guard) = &mut block.body[1] else {
            unreachable!()
        };
        let Statement::TryStatement(cleanup) = &mut guard.finalizer.as_mut().unwrap().body[0]
        else {
            unreachable!()
        };
        cleanup.block = finalizer;
        if original.handler.is_some() {
            guard.block.body.push(statement.take_in(&self.allocator));
        } else {
            std::mem::swap(&mut guard.block, &mut original.block);
        }
        *statement = wrapper;
    }
}
