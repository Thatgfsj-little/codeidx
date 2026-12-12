use std::path::Path;

use codeidx_lsp::LspBridge;
use codeidx_project::callflow::{trace_calls, TraceConfidence, TraceDirection, TraceOptions};
use codeidx_project::ProjectManager;

const ROOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/gdscript-project"
);

fn project() -> ProjectManager {
    let pm = ProjectManager::new();
    pm.mount_with_auto_sync(Path::new(ROOT), false, false)
        .unwrap();
    pm
}

#[test]
fn gdscript_outline_search_and_source_agree() {
    project()
        .with_project(Path::new(ROOT), |ctx| {
            let file = "player.gd";
            let outline = ctx.store.file_outline(file)?;
            for (name, kind) in [
                ("Player", "class"),
                ("Counter", "class"),
                ("max_health", "field"),
                ("health_changed", "signal"),
                ("ICON_PATH", "const"),
                ("State", "enum"),
                ("MOVING", "const"),
                ("apply_health", "method"),
            ] {
                let entry = outline.iter().find(|s| s.name == name).unwrap();
                assert_eq!(entry.kind, kind);
                let source = ctx.store.read_symbol(file, name)?.unwrap();
                assert_eq!(
                    (source.start_line, source.end_line),
                    (entry.start_line, entry.end_line)
                );
                assert!(source.code.contains(name) && !source.code.contains("# file:"));
                let hits = ctx.store.search_keyword(name, 10)?;
                assert!(
                    hits.iter().any(|hit| hit.file == file
                        && hit.symbol.as_deref() == Some(name)
                        && hit.snippet.contains(name)),
                    "{name}: {hits:?}"
                );
            }
            let ready = ctx.store.read_symbol(file, "_ready")?.unwrap();
            assert!(ready.code.ends_with("self.apply_health(local + BONUS)"));
            assert!(ctx.store.read_symbol(file, "local")?.is_none());
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn gdscript_trace_stays_in_script_and_class_without_an_lsp() {
    let pm = project();
    let bridge = LspBridge::new(60);
    let trace = |file: &str, symbol: &str, direction| {
        trace_calls(
            &pm,
            Some(&bridge),
            ROOT,
            TraceOptions {
                file_path: Some(file.into()),
                symbol: Some(symbol.into()),
                direction,
                max_depth: 1,
                ..Default::default()
            },
        )
    };
    let up = trace("player.gd", "apply_health", TraceDirection::Up)
        .await
        .unwrap();
    assert_eq!((up.lsp_attempted, up.lsp_refined), (0, 0));
    assert!(up.lsp_degraded);
    assert!(bridge.active_lsps(Path::new(ROOT)).is_empty());
    let callers = up.roots[0]
        .children
        .iter()
        .map(|n| n.location.symbol.as_str())
        .collect::<Vec<_>>();
    assert_eq!(callers, ["_ready", "reset"], "{up:?}");
    for (file, caller, line) in [
        ("player.gd", "start", 12),
        ("player.gd", "_init", 25),
        ("hud.gd", "redraw_meter", 6),
    ] {
        let down = trace(file, caller, TraceDirection::Down).await.unwrap();
        let children = &down.roots[0].children;
        assert_eq!(children.len(), 1, "{down:?}");
        assert_eq!(children[0].location.file, file);
        assert_eq!(children[0].location.line, line);
        assert_eq!(children[0].confidence, Some(TraceConfidence::Unique));
    }
    let dynamic = trace("player.gd", "dynamic", TraceDirection::Down)
        .await
        .unwrap();
    let children = &dynamic.roots[0].children;
    assert_eq!(children.len(), 4);
    assert!(children.iter().all(|n| n.dynamic && n.candidates == 0));
}
