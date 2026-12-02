//! 溯源维度（provenance）：这棵树"是什么版本"以及"内容是否一致"。
//!
//! 设计边界（必须如实呈现，不得夸大）：
//! - git 身份通过 `git` CLI 子进程读取；git 不存在、目录非仓库、
//!   或命令失败时 `detected=false` 且 `reason` 给出具体原因，
//!   其余字段保持零值，调用方不得把"读不到"当成"干净"。
//! - 内容指纹只覆盖**已索引文件**（scope=indexed_files）。walker 跳过的
//!   二进制、超限、非受支持语言文件不参与计算，因此指纹相同只证明
//!   "已索引源码一致"，不证明整个目录逐字节一致。

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use codeidx_protocol::tools::{GitProvenance, TreeProvenance};

use crate::manager::FileRecord;

/// 指纹覆盖范围常量：当前仅已索引文件。
pub const FINGERPRINT_SCOPE: &str = "indexed_files";

/// git CLI 单次只读调用；非零退出或无法启动都返回 Err(原因)。
///
/// `--no-optional-locks`：禁止 git status 顺手刷新 .git/index。否则自动同步
/// 每轮刷新溯源都会写 index → 触发监听事件 → 再次同步，形成自激循环。
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("git not available: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let code = out.status.code().unwrap_or(-1);
        return Err(if err.is_empty() {
            format!("git {} exited {code}", args.join(" "))
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

/// 读取一棵树的 git 身份。失败一律降级为 detected=false + reason，不 panic。
pub fn git_provenance(root: &Path) -> GitProvenance {
    let mut info = GitProvenance {
        detected: false,
        head: String::new(),
        branch: String::new(),
        dirty_tracked: 0,
        untracked: 0,
        linked_worktree: false,
        common_dir: String::new(),
        reason: String::new(),
    };
    // 必须是工作树内部；裸仓库和普通目录都在这里被挡掉。
    match git(root, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(answer) if answer == "true" => {}
        Ok(other) => {
            info.reason = format!("not inside a git work tree: {other}");
            return info;
        }
        Err(reason) => {
            info.reason = reason;
            return info;
        }
    }
    match git(root, &["rev-parse", "HEAD"]) {
        Ok(head) => info.head = head,
        Err(reason) => {
            // 新仓库尚无提交：工作树成立但 HEAD 不存在。
            info.reason = reason;
            return info;
        }
    }
    info.detected = true;
    // 分支名；detached HEAD 时 git 返回 "HEAD"，统一改写为空串加标注。
    info.branch = match git(root, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(name) if name != "HEAD" => name,
        Ok(_) => {
            info.reason = "detached HEAD".into();
            String::new()
        }
        Err(reason) => {
            info.reason = reason;
            String::new()
        }
    };
    if let Ok(status) = git(root, &["status", "--porcelain", "--untracked-files=normal"]) {
        for line in status.lines() {
            if line.starts_with("??") {
                info.untracked += 1;
            } else if !line.trim().is_empty() {
                info.dirty_tracked += 1;
            }
        }
    } else {
        info.reason = "git status unavailable: dirty counts unknown".into();
    }
    // linked worktree 判定：git-common-dir 与 git-dir 不同即为挂载出来的工作树。
    if let (Ok(common), Ok(own)) = (
        git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        ),
        git(root, &["rev-parse", "--path-format=absolute", "--git-dir"]),
    ) {
        info.linked_worktree = common != own;
        info.common_dir = common;
    }
    info
}

/// 已索引文件内容指纹：对 (rel_path, blake3) 按路径排序后再整体哈希一次。
///
/// 路径与哈希之间插 NUL、记录之间插换行，避免不同切分拼出同一字节流。
pub fn content_fingerprint(files: &std::collections::HashMap<String, FileRecord>) -> String {
    let ordered: BTreeMap<&str, &str> = files
        .iter()
        .map(|(rel, rec)| (rel.as_str(), rec.hash.as_str()))
        .collect();
    let mut hasher = blake3::Hasher::new();
    for (rel, hash) in &ordered {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

/// git 身份读取失败的零值形态（detected=false，reason 必须非空）。
pub fn git_unavailable(reason: &str) -> GitProvenance {
    GitProvenance {
        detected: false,
        head: String::new(),
        branch: String::new(),
        dirty_tracked: 0,
        untracked: 0,
        linked_worktree: false,
        common_dir: String::new(),
        reason: reason.to_owned(),
    }
}

/// 以已读取的 git 身份组装溯源（mount 时 git 与构建并行，汇合后调用）。
pub fn with_git(
    git: GitProvenance,
    files: &std::collections::HashMap<String, FileRecord>,
) -> TreeProvenance {
    TreeProvenance {
        git,
        content_fingerprint: content_fingerprint(files),
        fingerprint_files: files.len() as u64,
        fingerprint_scope: FINGERPRINT_SCOPE.to_owned(),
    }
}

/// 组装整棵树的溯源信息。
pub fn tree_provenance(
    root: &Path,
    files: &std::collections::HashMap<String, FileRecord>,
) -> TreeProvenance {
    with_git(git_provenance(root), files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::FileRecord;
    use std::collections::HashMap;
    use std::process::Command;

    fn rec(hash: &str) -> FileRecord {
        FileRecord {
            mtime: 0,
            size: 0,
            hash: hash.to_owned(),
        }
    }

    fn files(pairs: &[(&str, &str)]) -> HashMap<String, FileRecord> {
        pairs
            .iter()
            .map(|(rel, hash)| ((*rel).to_owned(), rec(hash)))
            .collect()
    }

    /// 非 git 目录：detected=false 且 reason 非空（不得冒充干净仓库）。
    #[test]
    fn non_git_directory_detected_false_with_reason() {
        let dir = std::env::temp_dir().join(format!(
            "codeidx-prov-nogit-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let git = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        // git 不可用时也必须 detected=false + reason 非空（同一契约）。
        assert!(!git.detected, "非 git 目录不得报 detected=true");
        assert!(!git.reason.is_empty(), "读不到必须给 reason");
        assert!(git.head.is_empty());
    }

    /// 同内容不同目录 → 指纹相等（指纹只看相对路径 + 哈希）。
    #[test]
    fn identical_content_different_dir_same_fingerprint() {
        let a = files(&[("src/a.rs", "h1"), ("src/b.rs", "h2")]);
        let b = files(&[("src/b.rs", "h2"), ("src/a.rs", "h1")]);
        assert_eq!(content_fingerprint(&a), content_fingerprint(&b));
    }

    /// 改一字节（哈希变）→ 指纹不同。
    #[test]
    fn one_byte_change_changes_fingerprint() {
        let a = files(&[("src/a.rs", "h1")]);
        let b = files(&[("src/a.rs", "h1x")]);
        assert_ne!(content_fingerprint(&a), content_fingerprint(&b));
    }

    /// 路径重命名（哈希不变）→ 指纹不同（指纹覆盖路径身份）。
    #[test]
    fn path_rename_changes_fingerprint() {
        let a = files(&[("src/a.rs", "h1")]);
        let b = files(&[("src/renamed.rs", "h1")]);
        assert_ne!(content_fingerprint(&a), content_fingerprint(&b));
    }

    /// git 可用性探测：不可用则跳过真实仓库用例并打印原因。
    fn git_available() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    fn run_git(dir: &std::path::Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "codeidx-prov-git-{tag}-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        run_git(&dir, &["init", "-q"]);
        run_git(&dir, &["config", "user.email", "t@t"]);
        run_git(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("a.rs"), "fn a() {}\n").expect("write");
        run_git(&dir, &["add", "."]);
        run_git(&dir, &["commit", "-q", "-m", "init"]);
        dir
    }

    /// git 仓库 clean：detected=true、HEAD 为 40 位、dirty/untracked 均 0。
    #[test]
    fn git_clean_repo_reports_head_and_zero_dirty() {
        if !git_available() {
            eprintln!("skip git_clean_repo: git CLI unavailable");
            return;
        }
        let dir = init_repo("clean");
        let git = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(git.detected);
        assert_eq!(git.head.len(), 40, "HEAD 完整哈希");
        assert!(git.head.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(git.dirty_tracked, 0);
        assert_eq!(git.untracked, 0);
    }

    /// git 仓库 dirty：改已跟踪文件 → dirty_tracked 计数。
    #[test]
    fn git_dirty_tracked_counted() {
        if !git_available() {
            eprintln!("skip git_dirty_tracked: git CLI unavailable");
            return;
        }
        let dir = init_repo("dirty");
        std::fs::write(dir.join("a.rs"), "fn a() { let _ = 1; }\n").expect("edit");
        let git = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(git.detected);
        assert_eq!(git.dirty_tracked, 1, "一处已跟踪改动");
        assert_eq!(git.untracked, 0);
    }

    /// git 仓库 untracked：新增未跟踪文件 → untracked 计数。
    #[test]
    fn git_untracked_counted() {
        if !git_available() {
            eprintln!("skip git_untracked: git CLI unavailable");
            return;
        }
        let dir = init_repo("untracked");
        std::fs::write(dir.join("new.txt"), "x\n").expect("new file");
        let git = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(git.detected);
        assert_eq!(git.dirty_tracked, 0);
        assert_eq!(git.untracked, 1, "一个未跟踪文件");
    }
}
