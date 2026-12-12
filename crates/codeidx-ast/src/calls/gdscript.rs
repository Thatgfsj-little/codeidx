//! GDScript script/inner-class calls. Restrict lookup to one lexical class,
//! even when unrelated scripts or nested classes have identical names.

use std::collections::HashMap;

use tree_sitter::Node;

use super::{first_named, CallTarget};

type Methods<'a> = HashMap<&'a str, Option<CallTarget>>;

#[derive(Default)]
pub(super) struct Scopes<'a> {
    methods: HashMap<usize, Methods<'a>>,
    locals: HashMap<usize, HashMap<&'a str, usize>>,
}

impl<'a> Scopes<'a> {
    pub(super) fn resolve(&mut self, call: Node, token: Node, text: &'a str) -> Option<CallTarget> {
        if token.kind() != "identifier" || call.has_error() {
            return None;
        }
        let bare = match call.kind() {
            "call" => true,
            "attribute_call" => {
                // The grammar flattens a.b.c() into siblings. Only self.foo()
                // has a direct, known receiver. A later .bar() is dynamic.
                let receiver = call.prev_named_sibling()?;
                if receiver.prev_named_sibling().is_some()
                    || receiver.kind() != "identifier"
                    || text.get(receiver.byte_range()) != Some("self")
                {
                    return None;
                }
                false
            }
            _ => return None,
        };
        let name = text.get(token.byte_range())?;
        let mut scope = call.parent()?;
        loop {
            match scope.kind() {
                "source" | "class_body" => {
                    let methods = self
                        .methods
                        .entry(scope.id())
                        .or_insert_with(|| declarations(scope, text));
                    return methods.get(name)?.clone();
                }
                // Deferred code is not a direct call by the enclosing function.
                "lambda" | "ERROR" => return None,
                "body" if bare => {
                    let locals = self.locals.entry(scope.id()).or_insert_with(|| {
                        let mut cursor = scope.walk();
                        scope
                            .named_children(&mut cursor)
                            .filter(|n| {
                                matches!(n.kind(), "variable_statement" | "const_statement")
                            })
                            .filter_map(|n| {
                                Some((
                                    text.get(n.child_by_field_name("name")?.byte_range())?,
                                    n.start_byte(),
                                ))
                            })
                            .collect()
                    });
                    if locals.get(name).is_some_and(|&pos| pos < call.start_byte()) {
                        return None;
                    }
                }
                "function_definition" | "constructor_definition" if bare => {
                    let params = scope.child_by_field_name("parameters")?;
                    let mut cursor = params.walk();
                    for mut param in params.named_children(&mut cursor).filter(|n| !n.is_extra()) {
                        while param.kind() != "identifier" {
                            param = first_named(param)?;
                        }
                        if text.get(param.byte_range()) == Some(name) {
                            return None;
                        }
                    }
                }
                "for_statement"
                    if bare
                        && text.get(scope.child_by_field_name("left")?.byte_range())
                            == Some(name) =>
                {
                    return None;
                }
                _ => {}
            }
            scope = scope.parent()?;
        }
    }
}

fn declarations<'a>(scope: Node, text: &'a str) -> Methods<'a> {
    let mut cursor = scope.walk();
    let method = scope.kind() == "class_body"
        || scope.named_children(&mut cursor).any(|n| {
            n.kind() == "class_name_statement"
                && n.child_by_field_name("name")
                    .is_some_and(|name| !name.is_missing())
        });
    let mut table = HashMap::new();
    for node in scope.named_children(&mut cursor) {
        let name = match node.kind() {
            "constructor_definition" => "_init",
            "function_definition" => {
                let Some(name) = node
                    .child_by_field_name("name")
                    .and_then(|n| text.get(n.byte_range()))
                else {
                    continue;
                };
                name
            }
            _ => continue,
        };
        let line = node.start_position().row as u32 + 1;
        let target = if method {
            CallTarget::LocalMethod(line)
        } else {
            CallTarget::LocalFunction(line)
        };
        table
            .entry(name)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(target));
    }
    table
}
