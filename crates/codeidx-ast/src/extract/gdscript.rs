//! Godot 4：class_name 命名整个脚本，而不是把成员包在自己的子树中。

use tree_sitter::Node;

use super::{collapse_ws, truncate_sig, Extractor, SymbolKind};
use crate::calls::first_named;

impl Extractor<'_> {
    pub(super) fn gdscript_container(&self, node: Node) -> Option<String> {
        let declaration = match node.kind() {
            "source" => {
                let mut cursor = node.walk();
                let script = node
                    .named_children(&mut cursor)
                    .find(|child| child.kind() == "class_name_statement")?;
                script
            }
            "class_definition" | "enum_definition" => node,
            _ => return None,
        };
        declaration
            .child_by_field_name("name")
            .filter(|n| !n.is_missing())
            .map(|n| self.text_of(n))
    }

    pub(super) fn handle_gdscript_def(&mut self, node: Node, mut parent: Option<String>) {
        use SymbolKind::*;
        let Some(scope) = node.parent() else { return };
        // 不把方法体、属性访问器、lambda 中的局部变量或常量提升为成员。
        if !matches!(scope.kind(), "source" | "class_body" | "enumerator_list") {
            return;
        }
        let kind = match node.kind() {
            "class_name_statement" => {
                parent = None;
                Class
            }
            "class_definition" => Class,
            "function_definition" | "constructor_definition" => {
                if parent.is_some() {
                    Method
                } else {
                    Fn
                }
            }
            "signal_statement" => Signal,
            "variable_statement" | "export_variable_statement" | "onready_variable_statement" => {
                Field
            }
            "const_statement" | "enumerator" => Const,
            "enum_definition" => Enum,
            _ => return,
        };
        let name = match node.kind() {
            // grammar 将构造函数名编码为匿名 _init token。
            "constructor_definition" => "_init".to_owned(),
            _ => {
                let field = if node.kind() == "enumerator" {
                    "left"
                } else {
                    "name"
                };
                let Some(token) = node.child_by_field_name(field).filter(|n| !n.is_missing())
                else {
                    return; // 匿名枚举只提取各枚举项。
                };
                self.text_of(token)
            }
        };
        // GDScript 中 // 常见于 res:// 路径，并非行注释。
        let end = node
            .child_by_field_name("body")
            .or_else(|| node.child_by_field_name("setget"))
            .map_or(node.end_byte(), |body| body.start_byte());
        let head = self.src.get(node.start_byte()..end).unwrap_or_default();
        let signature = truncate_sig(&collapse_ws(head));
        self.push_symbol(kind, &name, node, parent, signature);
    }

    pub(super) fn gdscript_ref(&self, node: Node) -> Option<String> {
        if !matches!(node.kind(), "call" | "attribute_call" | "type") {
            return None;
        }
        let name = first_named(node)?;
        (name.kind() == "identifier" && !name.is_missing()).then(|| self.text_of(name))
    }
}
