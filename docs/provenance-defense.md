# 0.2.0 溯源防御验收记录（蓝队）

边界：仅在 local/prov-blue 工作树修改；没有 push、远端 Issue/PR、npm publish，也未修改验收夹具。

## 主动加固与红队结论

- R1（真缺陷，红线 1/2）：HEAD 使用 `rev-parse --verify HEAD^{commit}`，拒绝不存在的对象。空候选路径另行拒绝，避免 `git -C ""` 查询服务当前目录。
- R2（真缺陷，红线 1）：`ls-files -v -z` 检测 assume-unchanged / skip-worktree；存在标记或标记读取失败时 dirty_counts_known=false，并给 reason。
- R3（真缺陷，资源边界）：普通文件大小预检及读取预算均以 2 GiB 为上限；超限返回 unknown、空 sha256 和明确 skipped note，绝不把未计算冒充哈希。
- R4（真缺陷，红线 2/6）：命中候选时固定提示 buildinfo 自报、未签名、可伪造；拒绝非 40 位十六进制、额外 TSV 字段及重复 revision。
- 主动发现（红线 1/3/6）：手动 sync 全量复核已索引文件，避免依赖 Git 自身可能省略的脏文件清单；无 Git、未跟踪文件、相同 mtime+size 也能刷新指纹。
- 主动发现（红线 1/4）：compact 追加不一致快照警告；快照复核从只比较 HEAD 扩为全部 Git 身份，状态变化也会被标记。
- 主动发现（红线 1/6）：产物 sha256、格式、大小和 buildinfo 由同一次读取取得；避免按路径二次 open / 二次读取拼接不同文件。
- 主动发现（红线 5）：集中 Git 命令构造，保持固定 locale、--no-optional-locks；禁用 fsmonitor hook、禁止 lazy fetch，并清除可能劫持候选路径的 Git 环境变量。
- 其余检查：运行时代码 Git 命令均经过唯一包装；测试搭建 Git 仓库的写命令仅在 cfg(test) 中。以 - 开头的路径是 -C 的值，无 pathspec 拼接；无需再插 --。buildinfo 对 as usize、偏移、切片逐处检查，find_magic 改用有界 windows/checked 运算。
- linked_worktree 保留 bool 协议；布局读不到时 common_dir 为空且 reason 写 unknown，协议注释说明 false 未必代表非 linked。

## 变异验证

运行 `python3 scripts/provenance_mutations.py`：21/21 变异均命中断言失败（cargo exit 101），每项 finally 恢复原文件。结果保存在 target/provenance-mutations.json。

| 测试 | 锁住行为 / 变异后的失败 |
|---|---|
| missing_head_commit_is_not_detected | 去掉对象校验，错误 detected=true，断言失败 |
| assume_unchanged_makes_dirty_state_unknown | 绕过标记检测，known=true，断言失败 |
| skip_worktree_makes_dirty_state_unknown | 绕过标记检测，known=true，断言失败 |
| scan_rejects_oversized_metadata_without_reading | 移除预检，测试 Reader 立即 panic：oversized metadata must stop before reading |
| real_go_binary_matches_baseline_tree（增强） | 删除未签名风险提示，notes 断言失败 |
| invalid_or_extended_vcs_revision_is_ignored | 关闭非法/重复校验，injected 被当成有效 revision，断言失败 |
| empty_git_path_is_not_the_process_directory | 删除空路径保护，继承本仓库身份，detected 断言失败 |
| manual_sync_rehashes_without_git | 取消全量复核，modified=0 而非 1 |
| compact_compare_reports_inconsistent_snapshot | 隐藏警告，snapshot_consistent=0 文本断言失败 |
| buildinfo_window_is_captured_from_the_hashed_stream | 窗口替换成其他字节，go_version 为空，断言失败 |
| fingerprint_scope_excludes_unindexed_resources | scope 改成 whole_tree，indexed_files 断言失败 |
| real_novcs_binary_never_guesses_a_match（增强） | 无 revision 猜第一个候选，matched_tree 非空断言失败 |
| git_command_fixes_locale_and_disables_optional_locks | 分别改坏 locale、锁参数、Git 环境隔离、lazy-fetch，四个变异均触发参数/env 断言失败 |
| compare_report_hardcoded_fields_always_present（增强） | 给 snapshot_note 加 skip_serializing_if，零值字段缺失断言失败 |
| tsv_cell_escapes_all_record_and_cell_separators | 绕过转义，反斜杠/Tab/CR/LF 期望值断言失败 |
| readme_preserves_provenance_boundaries | 文档把 buildinfo 写成不可伪造签名，边界断言失败 |
| provenance_does_not_run_candidate_fsmonitor_hook | 移除 fsmonitor 禁用，真实 hook 写标记，断言失败 |
| artifact_is_read_without_executing_it | 临时加入执行产物逻辑，shell 产物写标记，断言失败 |

补充（未单独做变异，不计入上述有效性数）：oversized_sparse_artifact_skips_hash_and_buildinfo 使用稀疏文件验证公开 API；provenance_does_not_rewrite_git_index 比对真实 index 字节。

## 验收结果

- cargo fmt --all --check：通过。
- cargo test --offline --workspace：286 passed，0 failed，3 ignored（既有真实模型/外部条件测试）。
- cargo clippy --offline --workspace --all-targets：通过；只有既有 call_targets.rs:259 collapsible_if 与 output_search.rs:108 unnecessary_unwrap 两项 warning。
- cargo build --offline --bin codeidx-mcp：通过。
- bb_provenance.mjs：26/26 PASS。
- git diff --check：通过。
- Cargo.lock 自动把 7 个 workspace package version 从 0.1.0 对齐现有 Cargo.toml 的 0.2.0；没有升级外部依赖。output_status.rs 与 compare.rs 的额外改动仅为 fmt，使全仓 fmt 检查通过。

## 仍有边界 / 未验证

- 不做产物密码学验签；匹配仅是 unsigned buildinfo 的自报提交一致。
- 不保证读取过程中原地改写产物的原子快照；同一次字节流的一致性已修复并测试。
- 非普通文件直接拒绝；对普通文件的打开前后仍有文件系统竞态窗口，未做平台专属 O_NONBLOCK/O_NOFOLLOW 改造。
- 2 GiB 以下的慢存储仍可能长时间阻塞，尚无取消/超时预算；本轮修复的是无界大文件扫描。
- lazy fetch 禁用经本机 git 2.47 文档和命令环境断言验证，未搭建真实远端 partial-clone 网络捕获验收。
- linked_worktree 布局异常分支及 ABA 式快照回退未做确定性注入回归，不能声称覆盖所有并发交错。
- 外部 tools/search 等旧 compact 格式中部分字符串使用已有 JSON escaping；本轮溯源 TSV 路径统一 tsv_cell，未重写无关输出协议。
- 未运行 release 构建与 npm 发布；由 lead 集成验收处理。
