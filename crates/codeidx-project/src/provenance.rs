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
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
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

/// 组装整棵树的溯源信息。
pub fn tree_provenance(
    root: &Path,
    files: &std::collections::HashMap<String, FileRecord>,
) -> TreeProvenance {
    TreeProvenance {
        git: git_provenance(root),
        content_fingerprint: content_fingerprint(files),
        fingerprint_files: files.len() as u64,
        fingerprint_scope: FINGERPRINT_SCOPE.to_owned(),
    }
}
