use codeidx_ast::{detect_lang, parse_file_with_calls, CallSiteKind, CallTarget, Lang, SymbolKind};

const SCRIPT: &str = include_str!("../../../tests/fixtures/gdscript-project/player.gd");

#[test]
fn godot4_script_symbols_and_chunks() {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_gdscript::LANGUAGE.into())
        .unwrap();
    let tree = parser.parse(SCRIPT, None).unwrap();
    assert!(
        !tree.root_node().has_error(),
        "{}",
        tree.root_node().to_sexp()
    );
    assert_eq!(detect_lang("scripts/player.gd"), Some(Lang::GdScript));
    for path in ["player.gd.uid", "project.godot", "level.tscn", "icon.tres"] {
        assert_eq!(detect_lang(path), None);
    }
    let (parsed, _) = parse_file_with_calls(Lang::GdScript, "player.gd", SCRIPT);
    let symbols = parsed
        .symbols
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.kind,
                s.parent.as_deref(),
                s.start_line,
                s.end_line,
            )
        })
        .collect::<Vec<_>>();
    use SymbolKind::*;
    let player = Some("Player");
    let counter = Some("Counter");
    assert_eq!(
        symbols,
        [
            ("Player", Class, None, 1, 1),
            ("health_changed", Signal, player, 3, 3),
            ("max_health", Field, player, 4, 4),
            ("label", Field, player, 5, 5),
            ("ICON_PATH", Const, player, 6, 6),
            ("State", Enum, player, 7, 7),
            ("IDLE", Const, Some("State"), 7, 7),
            ("MOVING", Const, Some("State"), 7, 7),
            ("LEFT", Const, player, 8, 8),
            ("RIGHT", Const, player, 8, 8),
            ("Counter", Class, player, 10, 15),
            ("value", Field, counter, 11, 11),
            ("reset", Method, counter, 12, 13),
            ("start", Method, counter, 14, 15),
            ("_init", Method, player, 17, 18),
            ("_ready", Method, player, 20, 23),
            ("reset", Method, player, 25, 26),
            ("apply_health", Method, player, 28, 29),
            ("dynamic", Method, player, 31, 35),
        ]
    );
    assert!(parsed
        .chunks
        .iter()
        .all(|c| c.text.starts_with("# file: player.gd symbol: ")));
    assert!(parsed
        .refs
        .iter()
        .any(|r| r.name == "apply_health" && r.line == 23));
    assert!(parsed.refs.iter().any(|r| r.name == "Node" && r.line == 1));
    assert_eq!(
        parsed.symbols[4].signature,
        r#"const ICON_PATH := "res://ui/player.svg""#
    );
    assert_eq!(
        parsed.symbols[17].signature,
        "func apply_health(value: int) -> void:"
    );
}

#[test]
fn direct_calls_bind_to_the_nearest_class_and_keep_token_coordinates() {
    use CallTarget::{LocalMethod, Unresolved};
    let (_, calls) = parse_file_with_calls(Lang::GdScript, "player.gd", SCRIPT);
    let targets = calls
        .iter()
        .map(|c| {
            assert_eq!(c.kind, CallSiteKind::Call);
            let line = SCRIPT.lines().nth(c.line as usize - 1).unwrap();
            assert_eq!(line.find(&c.name), Some(c.character as usize));
            (c.name.as_str(), c.line, c.target.clone())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        targets,
        [
            ("reset", 15, LocalMethod(12)),
            ("reset", 18, LocalMethod(25)),
            ("apply_health", 23, LocalMethod(28)),
            ("apply_health", 26, LocalMethod(28)),
            ("emit", 29, Unresolved),
            ("apply_health", 32, Unresolved),
            ("apply_health", 33, Unresolved),
            ("apply_health", 34, Unresolved),
            ("call", 35, Unresolved),
        ]
    );
}

#[test]
fn unnamed_script_keeps_shadowed_and_computed_calls_unresolved() {
    let script = r#"extends Node
func ping(): pass
func run():
    ping()
    var ping := func(): pass
    ping()
    self.ping()
    var callback := func(): self.ping()
func via_param(ping: Callable):
    ping()
func via_loop(items):
    for ping in items:
        ping()
func chain():
    self.ping().ping()
    (ping)()
    print("😀", ping())
"#;
    let (file, calls) = parse_file_with_calls(Lang::GdScript, "main.gd", script);
    assert!(file
        .symbols
        .iter()
        .all(|s| s.kind == SymbolKind::Fn && s.parent.is_none()));
    let resolved = calls
        .iter()
        .filter(|s| s.target != CallTarget::Unresolved)
        .map(|s| {
            assert_eq!(s.target, CallTarget::LocalFunction(2));
            (s.line, s.character)
        })
        .collect::<Vec<_>>();
    assert_eq!(resolved, [(4, 4), (7, 9), (15, 9), (17, 16)], "{calls:?}");
}
