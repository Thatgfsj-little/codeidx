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
///
/// 强制 `LC_ALL=C`、`LANG=C`：git 的 stderr 文案随系统 locale 变化（中文系统
/// 上 reason 会是中文），会让输出不确定、消费方无法稳定匹配。固定为英文。
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    // git -C "" 不切换目录，不能把服务进程的仓库认成空路径对应的候选。
    if root.as_os_str().is_empty() {
        return Err("empty git work tree path".into());
    }
    let out = git_command(root, args)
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

/// 集中构造只读 Git 命令，供命令契约测试核验参数和 locale。
fn git_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    // 服务进程可能带有其他仓库的 Git 环境变量，不能让它覆盖候选路径。
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
    ] {
        command.env_remove(variable);
    }
    command
        .env("LC_ALL", "C")
        .env("LANG", "C")
        // 部分克隆的缺失对象不得触发隐式抓取；候选配置也不能启动 fsmonitor hook。
        .env("GIT_NO_LAZY_FETCH", "1")
        .arg("--no-optional-locks")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-C")
        .arg(root)
        .args(args);
    command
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
        dirty_counts_known: false,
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
    match git(root, &["rev-parse", "--verify", "HEAD^{commit}"]) {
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
            push_reason(&mut info.reason, "detached HEAD");
            String::new()
        }
        Err(reason) => {
            push_reason(&mut info.reason, &reason);
            String::new()
        }
    };
    // -z：NUL 分隔，文件名含换行也不会数错；--untracked-files=all：未跟踪
    // 目录展开到逐个文件（normal 模式会把整个新目录折叠成一行）。
    match git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    ) {
        Ok(status) => {
            let (tracked, untracked) = count_porcelain_z(&status);
            info.dirty_tracked = tracked;
            info.untracked = untracked;
            info.dirty_counts_known = true;
            match hidden_git_files(root) {
                Ok(0) => {}
                Ok(count) => {
                    info.dirty_counts_known = false;
                    push_reason(
                        &mut info.reason,
                        &format!(
                            "{count} files marked assume-unchanged/skip-worktree; git cannot see their changes"
                        ),
                    );
                }
                Err(reason) => {
                    info.dirty_counts_known = false;
                    push_reason(
                        &mut info.reason,
                        &format!("git index flags unavailable, dirty state unknown: {reason}"),
                    );
                }
            }
        }
        Err(reason) => {
            // 计数保持 0 但 dirty_counts_known=false：0 表示"未知"而非"干净"。
            push_reason(
                &mut info.reason,
                &format!("git status unavailable, dirty counts unknown: {reason}"),
            );
        }
    }
    // linked worktree 判定：git-common-dir 与 git-dir 不同即为挂载出来的工作树。
    match (
        git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        ),
        git(root, &["rev-parse", "--path-format=absolute", "--git-dir"]),
    ) {
        (Ok(common), Ok(own)) if !common.is_empty() && !own.is_empty() => {
            info.linked_worktree = common != own;
            info.common_dir = common;
        }
        (Err(reason), _) | (_, Err(reason)) => {
            push_reason(
                &mut info.reason,
                &format!("git worktree layout unknown: {reason}"),
            );
        }
        _ => push_reason(
            &mut info.reason,
            "git worktree layout unknown: empty git dir",
        ),
    }
    info
}

/// 自动同步需要额外监听的 git 目录。
///
/// 工作树根目录的递归监听覆盖不了两种情况：
/// 1. linked worktree 的 `.git` 是指向别处 gitdir 的文件；
/// 2. 主仓库的 refs 位于 common dir，提交只写 refs，不动工作树。
///
/// 返回 (gitdir, commondir, commondir/refs)，去重后由调用方监听；
/// 读不到时返回空 Vec，调用方据此退化为仅监听工作树。
pub fn git_watch_dirs(root: &Path) -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for args in [
        ["rev-parse", "--path-format=absolute", "--git-dir"],
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ] {
        if let Ok(dir) = git(root, &args) {
            let path = std::path::PathBuf::from(&dir);
            if path.is_dir() && !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    // refs 嵌在 common dir 下，提交分支只更新 refs/heads/<branch>，
    // 因此 refs 需要递归监听（objects 不监听：体积大、与 HEAD 无关）。
    if let Some(common) = dirs.last().cloned() {
        let refs = common.join("refs");
        if refs.is_dir() {
            dirs.push(refs);
        }
    }
    dirs
}

/// 检测 Git status 会隐藏的文件：assume-unchanged 与 skip-worktree。
fn hidden_git_files(root: &Path) -> Result<u64, String> {
    let output = git(root, &["ls-files", "-v", "-z"])?;
    Ok(output
        .split('\0')
        .filter(|entry| {
            entry
                .as_bytes()
                .first()
                .is_some_and(|tag| tag.is_ascii_lowercase() || *tag == b'S')
        })
        .count() as u64)
}

/// 多个原因用 "; " 拼接，避免后出现的原因覆盖先出现的（如 detached HEAD）。
fn push_reason(reason: &mut String, extra: &str) {
    if !reason.is_empty() {
        reason.push_str("; ");
    }
    reason.push_str(extra);
}

/// 解析 `git status --porcelain=v1 -z` 输出，返回 (已跟踪改动数, 未跟踪文件数)。
///
/// 每条记录为 "XY <path>"；重命名/复制（X 或 Y 为 R/C）后面还跟一个
/// 原路径字段，必须跳过，否则会被误数成另一条改动。
pub(crate) fn count_porcelain_z(status: &str) -> (u64, u64) {
    let mut tracked = 0u64;
    let mut untracked = 0u64;
    let mut fields = status.split('\0').filter(|f| !f.is_empty());
    while let Some(entry) = fields.next() {
        let code = entry.get(..2).unwrap_or("");
        if code == "??" {
            untracked += 1;
            continue;
        }
        if code == "!!" {
            continue; // 被忽略的文件，不算改动。
        }
        tracked += 1;
        if code.contains('R') || code.contains('C') {
            fields.next();
        }
    }
    (tracked, untracked)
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
        dirty_counts_known: false,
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

    #[test]
    fn git_command_fixes_locale_and_disables_optional_locks() {
        let command = git_command(Path::new("-candidate"), &["status", "--porcelain=v1", "-z"]);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-C",
                "-candidate",
                "status",
                "--porcelain=v1",
                "-z"
            ]
        );
        let env: std::collections::HashMap<_, _> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(env.get("GIT_DIR"), Some(&None));
        assert_eq!(env.get("GIT_WORK_TREE"), Some(&None));
        assert_eq!(env.get("GIT_INDEX_FILE"), Some(&None));
        assert_eq!(env.get("LC_ALL"), Some(&Some("C".to_owned())));
        assert_eq!(env.get("LANG"), Some(&Some("C".to_owned())));
        assert_eq!(env.get("GIT_NO_LAZY_FETCH"), Some(&Some("1".to_owned())));
    }

    #[cfg(unix)]
    #[test]
    fn provenance_does_not_run_candidate_fsmonitor_hook() {
        use std::os::unix::fs::PermissionsExt;
        if !git_available() {
            return;
        }
        let dir = init_repo("no-fsmonitor");
        let hook = dir.join(".git/monitor.sh");
        let marker = dir.join(".git/monitor-executed");
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\ntouch '{}'\nprintf 'token\\0'\n",
                marker.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
        run_git(&dir, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
        let info = git_provenance(&dir);
        let executed = marker.exists();
        std::fs::remove_dir_all(&dir).ok();
        assert!(info.detected);
        assert!(!executed, "候选 Git 配置不得启动 fsmonitor 可执行程序");
    }

    /// 空目录名不能继承 git -C 的当前工作目录语义。
    #[test]
    fn empty_git_path_is_not_the_process_directory() {
        let git = git_provenance(Path::new(""));
        assert!(!git.detected);
        assert!(!git.reason.is_empty());
        assert!(!git.dirty_counts_known);
    }

    /// git status 不应因刷新 stat cache 改写仓库 index。
    #[test]
    fn provenance_does_not_rewrite_git_index() {
        if !git_available() {
            return;
        }
        let dir = init_repo("readonly-index");
        let file = dir.join("a.rs");
        let original = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, "fn a() {}\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(original + std::time::Duration::from_secs(3))
            .unwrap();
        let index = dir.join(".git/index");
        let before = std::fs::read(&index).unwrap();
        let git = git_provenance(&dir);
        let after = std::fs::read(&index).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(git.dirty_counts_known);
        assert_eq!(before, after, "只读溯源不得更新 .git/index");
    }

    /// 指向不存在对象的分支不能被当成有效 HEAD。
    #[test]
    fn missing_head_commit_is_not_detected() {
        if !git_available() {
            return;
        }
        let dir = init_repo("missing-head");
        let branch = git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
        std::fs::write(
            dir.join(".git/refs/heads").join(branch),
            format!("{}\n", "deadbeef".repeat(5)),
        )
        .unwrap();
        let info = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(!info.detected);
        assert!(info.head.is_empty());
        assert!(!info.reason.is_empty());
    }

    /// status 忽略 assume-unchanged 的改动时必须把脏态标为未知。
    #[test]
    fn assume_unchanged_makes_dirty_state_unknown() {
        if !git_available() {
            return;
        }
        let dir = init_repo("assume-unchanged");
        run_git(&dir, &["update-index", "--assume-unchanged", "a.rs"]);
        std::fs::write(dir.join("a.rs"), "fn a() { let _ = 9; }\n").unwrap();
        let info = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(info.detected);
        assert!(!info.dirty_counts_known);
        assert!(
            info.reason
                .contains("1 files marked assume-unchanged/skip-worktree"),
            "{}",
            info.reason
        );
    }

    /// skip-worktree 同样使 Git status 无法作为干净状态证明。
    #[test]
    fn skip_worktree_makes_dirty_state_unknown() {
        if !git_available() {
            return;
        }
        let dir = init_repo("skip-worktree");
        run_git(&dir, &["update-index", "--skip-worktree", "a.rs"]);
        std::fs::write(dir.join("a.rs"), "fn a() { let _ = 9; }\n").unwrap();
        let info = git_provenance(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(info.detected);
        assert!(!info.dirty_counts_known);
        assert!(
            info.reason
                .contains("1 files marked assume-unchanged/skip-worktree"),
            "{}",
            info.reason
        );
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
