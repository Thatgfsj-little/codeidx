//! Evidence for static call graph resolution; not a semantic type checker.

use std::collections::HashMap;

use tree_sitter::Node;

use crate::calls::{field, first_named};
use crate::{CallTarget, Lang};

pub(crate) fn classify(lang: Lang, call: Node<'_>, target: Node<'_>, text: &str) -> CallTarget {
    if lang == Lang::Rust {
        return rust_target(target, text);
    }
    // Java and PHP may expose a bare method name separately from the receiver.
    if matches!(
        call.kind(),
        "member_call_expression"
            | "nullsafe_member_call_expression"
            | "scoped_call_expression"
            | "cascade_call_expression"
    ) || (lang == Lang::Java && field(call, &["object"]).is_some())
    {
        return CallTarget::Unresolved;
    }
    if is_bare(target)
        || (matches!(
            target.kind(),
            "generic_function" | "generic_name" | "template_function"
        ) && first_named(target).is_some_and(is_bare))
    {
        CallTarget::Bare
    } else {
        CallTarget::Unresolved
    }
}

pub(crate) fn callback(lang: Lang, node: Node<'_>, text: &str) -> Option<CallTarget> {
    // Bare arguments may be unrelated variables. Accept only an explicit path,
    // and only if the store finds a callable compatible with that qualifier.
    if lang != Lang::Rust || node.kind() != "scoped_identifier" {
        return None;
    }
    let target = rust_target(node, text);
    matches!(target, CallTarget::Owner(_) | CallTarget::Module(_)).then_some(target)
}

fn rust_target(target: Node<'_>, text: &str) -> CallTarget {
    match target.kind() {
        "generic_function" => field(target, &["function"])
            .or_else(|| first_named(target))
            .map_or(CallTarget::Unresolved, |inner| rust_target(inner, text)),
        "scoped_identifier" => {
            let Some(path) = field(target, &["path"]) else {
                return CallTarget::Unresolved;
            };
            let Some(name) = source(path, text) else {
                return CallTarget::Unresolved;
            };
            if name == "Self" {
                return rust_owner(target, text).map_or(CallTarget::Unresolved, CallTarget::Owner);
            }
            if path.kind() == "bracketed_type" {
                // <Type as Trait> requires implementation identity the index lacks.
                return first_named(path)
                    .and_then(|ty| rust_type(ty, target, text))
                    .map_or(CallTarget::Unresolved, CallTarget::Owner);
            }
            if path.kind() == "generic_type" {
                return rust_type(path, target, text)
                    .map_or(CallTarget::Unresolved, CallTarget::Owner);
            }
            let parts: Vec<_> = name.split("::").map(str::trim).collect();
            if let [owner] = parts.as_slice() {
                if owner.starts_with(char::is_uppercase) && valid_ident(owner) {
                    return CallTarget::Owner((*owner).to_owned());
                }
            }
            if parts
                .iter()
                .all(|part| valid_ident(part) && !part.starts_with(char::is_uppercase))
            {
                CallTarget::Module(parts.join("::"))
            } else {
                CallTarget::Unresolved
            }
        }
        "field_expression" => {
            let Some(receiver) = field(target, &["value"]) else {
                return CallTarget::Unresolved;
            };
            if receiver.kind() == "self" {
                return rust_owner(target, text).map_or(CallTarget::Unresolved, CallTarget::Owner);
            }
            if receiver.kind() == "identifier" {
                return rust_binding(receiver, text)
                    .flatten()
                    .map_or(CallTarget::Unresolved, CallTarget::Owner);
            }
            CallTarget::Unresolved
        }
        _ if is_bare(target) && rust_binding(target, text).is_none() => CallTarget::Bare,
        _ => CallTarget::Unresolved,
    }
}

fn rust_owner(site: Node<'_>, text: &str) -> Option<String> {
    let function = ancestors(site).find(|n| n.kind() == "function_item")?;
    let host = function.parent()?.parent()?;
    if host.kind() != "impl_item" {
        return None;
    }
    simple_type(field(host, &["type"])?, text)
}

fn rust_type(ty: Node<'_>, site: Node<'_>, text: &str) -> Option<String> {
    let name = simple_type(ty, text)?;
    if name == "Self" {
        rust_owner(site, text)
    } else {
        Some(name)
    }
}

fn simple_type(ty: Node<'_>, text: &str) -> Option<String> {
    match ty.kind() {
        "type_identifier" => source(ty, text)
            .filter(|name| valid_ident(name))
            .map(str::to_owned),
        "reference_type" | "generic_type" => simple_type(field(ty, &["type"])?, text),
        _ => None,
    }
}

/// Only follow direct, immutable pointers to a function declared in the file's
/// outer module. This is deliberately not Rust name resolution or data flow.
pub(crate) struct RustPointers<'tree, 'src> {
    root: Node<'tree>,
    items: HashMap<&'src str, Option<Node<'tree>>>,
}

impl<'tree, 'src> RustPointers<'tree, 'src> {
    pub(crate) fn new(root: Node<'tree>, text: &'src str) -> Self {
        let mut items = HashMap::new();
        let mut cursor = root.walk();
        for item in root.named_children(&mut cursor) {
            if let Some(name) = value_item_name(item, text) {
                items
                    .entry(name)
                    .and_modify(|node| *node = None)
                    .or_insert(Some(item));
            }
        }
        Self { root, items }
    }

    pub(crate) fn resolve(&self, token: Node<'tree>, text: &str) -> Option<Node<'tree>> {
        if token.kind() != "identifier" || self.items.is_empty() {
            return None;
        }
        let name = source(token, text)?;
        let binding = match rust_binding_node(token, text) {
            Some(binding) if binding.kind() == "let_declaration" => binding,
            Some(_) => return None,
            None => self.items.get(name).copied().flatten()?,
        };
        if !matches!(
            binding.kind(),
            "let_declaration" | "const_item" | "static_item"
        ) || binding.has_error()
            || field(binding, &["alternative"]).is_some()
            || named_child(binding, "mutable_specifier")
            || binding
                .prev_named_sibling()
                .is_some_and(|s| s.kind() == "attribute_item")
        {
            return None;
        }
        if binding.kind() == "let_declaration"
            && !field(binding, &["pattern"]).is_some_and(|p| p.kind() == "identifier")
        {
            return None;
        }
        let ty = field(binding, &["type"])?;
        if ty.kind() != "function_type" || field(ty, &["trait"]).is_some() {
            return None;
        }
        let value = field(binding, &["value"])?;
        if value.kind() != "identifier" || rust_binding_node(value, text).is_some() {
            return None;
        }
        let target = source(value, text)?;
        let function = self.items.get(target).copied().flatten()?;
        if function.kind() != "function_item" || function.has_error() {
            return None;
        }
        // Block-local items and imports have scope throughout the block, not
        // only after their declaration. Never borrow a binding from a different module.
        for (site, name) in [(token, name), (value, target)] {
            for scope in ancestors(site) {
                if matches!(scope.kind(), "mod_item" | "impl_item" | "trait_item") {
                    return None;
                }
                if scope.kind() == "block" {
                    let mut cursor = scope.walk();
                    if scope.named_children(&mut cursor).any(|item| {
                        item.kind() == "use_declaration"
                            || value_item_name(item, text) == Some(name)
                    }) {
                        return None;
                    }
                }
                if scope == self.root {
                    break;
                }
            }
        }
        Some(function)
    }
}

fn value_item_name<'src>(node: Node<'_>, text: &'src str) -> Option<&'src str> {
    if matches!(
        node.kind(),
        "function_item" | "const_item" | "static_item" | "struct_item"
    ) {
        source(field(node, &["name"])?, text)
    } else {
        None
    }
}

fn named_child(node: Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .any(|child| child.kind() == kind);
    found
}

/// Some(None) marks an untyped binding. Never skip a nearer shadowing binding
/// to infer the type of an outer parameter.
fn rust_binding(token: Node<'_>, text: &str) -> Option<Option<String>> {
    let binding = rust_binding_node(token, text)?;
    Some(
        field(binding, &["pattern"])
            .filter(|pattern| pattern.kind() == "identifier")
            .and_then(|_| field(binding, &["type"]))
            .and_then(|ty| rust_type(ty, token, text)),
    )
}

fn rust_binding_node<'tree>(token: Node<'tree>, text: &str) -> Option<Node<'tree>> {
    let name = source(token, text)?;
    let mut child = token;
    for node in ancestors(token) {
        if node.kind() == "block" {
            let mut prev = child.prev_named_sibling();
            while let Some(binding) = prev {
                if binding.kind() == "let_declaration" {
                    if binds(binding, name, text) {
                        return Some(binding);
                    }
                }
                prev = binding.prev_named_sibling();
            }
        }
        if matches!(node.kind(), "function_item" | "closure_expression") {
            if let Some(params) = field(node, &["parameters"]) {
                let mut cursor = params.walk();
                for param in params.named_children(&mut cursor) {
                    if binds(param, name, text)
                        || (param.kind() != "parameter" && contains_ident(param, name, text))
                    {
                        return Some(param);
                    }
                }
            }
            if node.kind() == "function_item" {
                break;
            }
        }
        if matches!(node.kind(), "match_arm" | "for_expression")
            && field(node, &["pattern"]).is_some_and(|p| contains_ident(p, name, text))
        {
            return Some(node);
        }
        if matches!(node.kind(), "if_expression" | "while_expression")
            && field(node, &["condition"]).is_some_and(|p| {
                matches!(p.kind(), "let_condition" | "let_chain") && contains_ident(p, name, text)
            })
        {
            return Some(node);
        }
        child = node;
    }
    None
}

fn binds(binding: Node<'_>, name: &str, text: &str) -> bool {
    field(binding, &["pattern"]).is_some_and(|pattern| contains_ident(pattern, name, text))
}

fn contains_ident(root: Node<'_>, name: &str, text: &str) -> bool {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "identifier" && source(node, text) == Some(name) {
            return true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return false;
            }
        }
    }
}

pub(crate) fn bare_macro_token(node: Node<'_>) -> bool {
    node.prev_sibling()
        .is_none_or(|prev| !matches!(prev.kind(), "::" | "." | "!"))
}

fn ancestors(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(node.parent(), |node| node.parent())
}

fn is_bare(node: Node<'_>) -> bool {
    matches!(node.kind(), "identifier" | "simple_identifier" | "name")
}

fn source<'a>(node: Node<'_>, text: &'a str) -> Option<&'a str> {
    text.get(node.byte_range())
}

fn valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}
