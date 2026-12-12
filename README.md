<a name="readme-top"></a>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/banner-light.svg">
    <img src=".github/assets/banner-light.svg" alt="Codeidx 本地代码索引，提供 MCP 和终端界面" width="860">
  </picture>
</p>

<h1 align="center">codeidx</h1>

<p align="center"><strong>给 AI 的代码索引 MCP，给开发者的原生终端界面。</strong></p>

<p align="center">
  <a href="#quick-start">快速开始</a> · <a href="#mcp">接入 MCP</a> · <a href="#terminal">终端界面</a> · <a href="#benchmark">实测数据</a> · <a href="#languages">语言支持</a>
</p>

> **仓库来源**：本仓库是 [Thatgfsj/codeidx](https://github.com/Thatgfsj/codeidx) 的延续，由同一作者维护。原账号受限期间，开发转到 `Thatgfsj-little` 账号继续，完整提交历史原样保留。问题与 PR 请提到本仓库。
>
> **在 DSH 里用**：[QiNuoTu/dsh-codeidx](https://github.com/QiNuoTu/dsh-codeidx) 是专为 DeepSeek Harness 打包的插件，内置本引擎（vendored 在其 `engine/`）、嵌入模型与索引观测面板。在 DSH 中使用 codeidx 请直接装那个插件，无需自己构建或配置 MCP。

## 在本地查代码

Codeidx 用 Rust 为项目建立索引。你可以找出跨文件的相关符号、读取实现片段，或借助本机语言服务器查询定义和引用。MCP 服务和终端界面使用同一套引擎，各自维护索引。

| 能力 | 用途 |
|---|---|
| **代码结构** | 用 RepoMap 看仓库里的关键符号，用文件大纲查看声明和行号 |
| **关键词和语义搜索** | 挂载后即可按关键词搜索。启用向量索引后可做语义搜索或混合排序 |
| **定义和引用** | 查询源码位置时按需启动本机语言服务器 |
| **按需索引** | 挂载时在内存中建索引，默认监听改动，卸载时释放项目索引并（Linux glibc 上）归还可回收的堆页 |

<a name="quick-start"></a>

## 快速开始

npm 包由启动器主包 `@thatgfsj/codeidx` 和 3 个平台子包组成，安装时 npm 只会下载与本机匹配的那一个：

| 平台 | 子包 | glibc 要求 |
|---|---|---|
| Linux x64 | `@thatgfsj/codeidx-linux-x64` | 2.39 及以上（Ubuntu 24.04+、Debian 13+） |
| Windows x64 | `@thatgfsj/codeidx-win32-x64` | — |
| macOS Apple Silicon | `@thatgfsj/codeidx-darwin-arm64` | — |

**Intel Mac、ARM Linux、其他平台**请从源码构建（见下文「从源码构建」）。Darwin x64 不提供预编译包。

```sh
npm install -g @thatgfsj/codeidx
```

安装后 `codeidx-mcp` 与 `codeidx-tui` 已在 `PATH` 上。npm 包使用 Node.js 启动器，需要 Node.js 20 或更高版本。其他平台或没有 Node.js 时从源码构建。

源码构建需要 [Rust stable](https://rustup.rs/) 与本机 C 编译、链接工具链，可能下载 ONNX Runtime。Windows 使用 Rust MSVC 工具链、C++ Build Tools 和 Windows SDK 10.0.19041 或更新版本。

```sh
git clone https://github.com/Thatgfsj-little/codeidx.git
cd codeidx
cargo build --locked --release --bin codeidx-mcp --bin codeidx-tui
```

可执行文件位于 `target/release/`，Windows 文件带 `.exe` 后缀。源码构建的原生可执行文件运行时无需 Python 或 Node.js。语言服务器按需单独安装。

<a name="mcp"></a>

## 接入 MCP

在支持 stdio 的 MCP 客户端中添加以下配置。配置位置与键名以客户端文档为准。npm 安装后 `command` 直接写 `codeidx-mcp`；从源码构建时换成 `target/release/codeidx-mcp` 的绝对路径，Windows 可写作 `C:/path/to/codeidx-mcp.exe`。

```json
{
  "mcpServers": {
    "codeidx": {
      "command": "codeidx-mcp"
    }
  }
}
```

先用 `mount_project` 挂载项目的绝对路径。已挂载随仓示例项目后，给 `search_code` 传入下列参数即可查到示例函数。

```json
{"path":"/absolute/path/to/codeidx/tests/fixtures/sample-project","query":"unicorn_marker_fn","mode":"keyword","top_k":1}
```

这次查询的结果如下（节选）。

```text
@"src/lib.rs"
1	27-32	15.98	"unicorn_marker_fn"	"pub fn unicorn_marker_fn(cfg: &GoldConfig) -> String {…"
```

### 控制索引范围

挂载默认索引项目内所有受支持语言的源文件，并遵循 `.gitignore`、`.ignore` 与 `.git/info/exclude`；`.git`、`node_modules`、`target`、`build`、`dist`、`.next`、`venv`、`__pycache__`、`.agent-index` 这些目录一律整棵剪枝，超过 512 KB 的文件和含 NUL 的二进制也不入索引。

需要进一步收窄时，在项目根放一个 `.codeidxignore`，语法与 `.gitignore` 相同，但只影响 codeidx 的索引范围，不改变 git 的行为。它的优先级高于 `.gitignore`，所以可以用 `!` 把 git 忽略掉的文件重新纳入索引：

```gitignore
# 搜索自己的仓库时，测试夹具和脚本往往是噪声
tests/fixtures/
scripts/

# 但这个由构建生成、被 .gitignore 排除的文件仍要能搜到
!src/generated_api.rs
```

没有这个文件时不排除任何额外内容：索引照常全量建立，**是否收窄由你决定**。

### 大仓库挂载与进度查询

挂载大仓库可能要几分钟，而 MCP 客户端通常对单次工具调用设有超时。为避免模型"一直等、等到报错、回头一看任务其实做完了"，`mount_project` 在后台构建索引，单次调用最多等待 `wait_ms`（默认 30 秒，上限 600 秒）：

- 预算内完成：返回与以往完全相同的完整报告，`status="mounted"`。
- 超出预算：立即返回 `status="mounting"`、`mounted=false` 与实时进度（阶段、已扫描/已解析/已入库文件数、预计剩余时间、建议重试间隔 `retry_after_ms`），索引在后台继续构建。

```text
# mount_project status=mounting mounted=0 path="/big/repo" phase=indexing files_total=42575 files_parsed=42575 files_indexed=18210 elapsed_ms=30001 eta_ms=40115 retry_after_ms=3000
```

收到 `mounting` 后，用同一 `path` 再调一次 `mount_project` 即可继续等待；同一路径只会有一个构建任务，重试**不会**重复建索引。挂载完成前，查询工具会报 `project is still mounting` 并附上进度，不会误报"未挂载"。`list_mounted_projects` 的 `mounting` 字段列出所有进行中的挂载；`unmount_project` 可以取消进行中的挂载。

同一条 stdio 连接可以在等待挂载时发送状态查询和取消请求。客户端需按 JSON-RPC `id` 匹配响应，等待完成后再发送依赖索引的查询。服务按输入顺序登记挂载和处理卸载，同一路径的等待者复用首个请求的配置。取消后，旧请求收到取消错误，可以立即重挂。每个连接同时最多保留 32 个挂载等待请求，达到上限时新增挂载请求会收到重试提示。其他工具仍顺序分发。Linux 和 macOS 可用 `node scripts/bb_mount_concurrency.mjs <codeidx-mcp>` 复测。

阶段依次为 `vector-init`（启用向量时首次加载嵌入模型，可能占十几秒）、`scanning`、`parsing`、`indexing`、`provenance`、`finishing`。

### 符号定位

`read_symbol` 的 `file_path` 可以省略。只给 `path` 与 `symbol_name` 时在全项目按名查找，唯一命中直接返回实现；同名符号存在多处定义时报错并逐行列出 `file:line`，补上 `file_path` 再查即可：

```json
{"path":"/absolute/path/to/repo","symbol_name":"parse_config"}
```

结果按文件分组，保留全局排名、行范围、分数和代码片段。正文位于 `content[0].text`，省略 `format` 时只返回 `compact` 正文。需要 JSON 或 Markdown 展示时，分别显式传 `format: "json"` 或 `format: "md"`。`tools/list` 一次返回全部 14 个工具。挂载后可直接调用任意查询工具。

搜索结果是文本片段，可能包含注释；`symbol` 是块的归属，不证明本次查询命中了定义。请用文件大纲或 LSP 复核。`read_symbol` 遇到同一文件的同名定义会报歧义，不会任选一条。

<details>
<summary>工具一览</summary>

| 查询目标 | 工具 |
|---|---|
| 项目生命周期 | `mount_project`、`unmount_project`、`list_mounted_projects`、`sync_project` |
| 仓库与文件结构 | `get_repo_map`、`get_file_outline` |
| 找代码与读取实现 | `search_code`、`read_symbol` |
| 调用链与影响范围 | `trace_calls` |
| 树的版本身份与内容对比 | `compare_trees`（`mount_project` 回执自带溯源） |
| 定义、引用和类型信息 | `lsp_definition`、`lsp_references`、`lsp_hover` |
| 产物溯源（无需挂载） | `inspect_artifact` |

`path` 为项目根目录的绝对路径，`file_path` 为项目内相对路径。LSP 行号从 1 开始，列号使用 UTF-16 代码单元计数，从 0 开始。stdio 使用逐行 JSON-RPC，日志走 stderr。详见[架构与协议](ARCHITECTURE.md)。

</details>

`trace_calls` 以指定函数或自动入口生成调用树。`direction` 支持 `down`、`up` 和 `both`，用节点的文件、行和符号作为 `from` 可继续展开。`unique` 和 `same_file` 表示静态候选，不是语义确认；`✓` 表示本地 LSP 确认了项目内定义。接收者无法确定时不会仅凭同名方法强行连边。`⇢` 表示调用点未解析到项目内定义，可能是外部依赖或动态调用。缺少 LSP 时仍可查询静态结果；发生精化回退时会在摘要中标明。调用图不是完整的引用分析，零条入边不代表可删除；应复核函数指针、测试、外部 API 和条件编译。语言尚未接入 LSP 时会明确报告未配置，但不影响该语言的基础文本索引。

<a name="provenance"></a>

## 溯源维度

同一份代码常有多个副本：主仓、`git worktree`、手工拷贝、别人发来的压缩包。`mount_project` 的回执和 `list_mounted_projects` 会说明当前挂载的是哪一份。

- **git 身份**：用只读 `git` 命令读取（`rev-parse`、`status --porcelain=v1 -z --untracked-files=all`，带 `--no-optional-locks`，不写 `.git/index`；固定 `LC_ALL=C` 使 `reason` 不随系统语言变化，清除可能指向其他仓库的进程 Git 环境变量，禁用候选目录的 fsmonitor hook 及缺失对象的隐式网络抓取），得到 HEAD、分支、已跟踪改动数 `dirty_tracked`、未跟踪文件数 `untracked`（逐个文件计数，未跟踪目录会展开），以及是否为 linked worktree。目录不是 git 工作树、没有 git 或还没有提交时，`detected=false`，`reason` 写明原因。**读不到不等于干净**，这时只能参考内容指纹。
- **`dirty_counts_known`**：`git status` 本身可能失败（例如 `.git/index` 损坏），此时 HEAD 仍读得到但脏状态读不到。这个字段为 `false` 时，`dirty_tracked`、`untracked` 的 `0` 和 `dirty` 的 `false` 一律表示**未知**，不表示工作区干净；原因见 `reason`。Git index 中存在 `assume-unchanged` / `skip-worktree` 标记，或无法读取这些标记时，也会标为未知，避免把 Git 隐藏的改动称作干净。compact 输出中：mount 溯源行与 list TSV 给出 `dirty_known=0` / `dirty_known` 列为 `0`；`compare_trees` 第二行和 `inspect_artifact` 候选行的 dirty 直接渲染为 `?`。
- **内容指纹** `content_fingerprint`：先按相对路径排序，再把每个已索引文件的 `(相对路径, blake3)` 一起做一次 blake3。`fingerprint_scope` 恒为 `indexed_files`，walker 跳过的二进制、超过 512KB 的文件、不支持的语言和忽略的目录都不参与计算。`sync_project` 及自动同步之后会重新计算指纹和 git 状态，读到的不是挂载时的旧值。

  自动同步按文件系统事件和 mtime、大小选择复核对象，并监听 git 的 gitdir / commondir / refs 来刷新 HEAD，linked worktree（`.git` 是文件）同样生效。`compare_trees` 比较的是索引快照，本身不重新读取磁盘。如果担心漏掉**等长改写且 mtime 还原**的文件，请先手动调用 `sync_project`。

  手动同步逐个读取索引范围内的源文件并复核 blake3，无需 Git。仅新增或内容变化的文件会解析、提取调用点并写入索引。只改 mtime 会刷新元数据。扫描后读取失败时，保留该文件的旧索引，`failed` 计入失败总数，`failed_files` 最多列出 20 条路径。

  `sync_project` 的 compact 和 JSON 回执都提供四个文件计数。`files_read` 统计尝试读取的文件（含失败），`files_hashed` 统计通过二进制和大小检查并完成哈希的文件，`files_parsed` 统计执行解析和调用提取的文件，`files_written` 统计成功写入的新增和修改文件，删除单列 `removed`。例如，6 个源文件均未变化时，回执包含 `files_read=6 files_hashed=6 files_parsed=0 files_written=0`。若只改动 1 个文件且同步成功，后两项均为 1。

| 结论 | 能证明 | 不能证明 |
|---|---|---|
| 指纹相同 | 已索引快照中的路径集合和每个文件的内容相同，与目录位置和 git 状态无关（以哈希比对为依据） | 整个目录逐字节相同，因为未索引的配置、资源和二进制可能不同；也不能证明两份代码来自同一个提交 |
| 指纹不同 | 至少一个已索引文件的内容不同，或者有文件新增、删除、重命名 | 具体哪里不同。要定位差异，请用 `compare_trees` |
| HEAD 相同 | 两份代码基于同一个提交 | 工作区内容相同。还要看 `dirty_tracked` 和 `untracked`，或者直接比较指纹 |

compact 回执的第二行就是溯源摘要。指纹只显示前 16 位，需要完整值时传 `format: "json"`：

```text
# provenance git=1 head=<40 位 sha> branch=main dirty_tracked=0 untracked=0 dirty_known=1 linked_worktree=0 fingerprint=0123456789abcdef… files=187 scope=indexed_files reason=""
```

`list_mounted_projects` 的 TSV 每行共 18 列。前 7 列不变（`path`、`files`、`symbols`、`vector`、`vector_degraded`、`vector_degraded_reason`、`lsps`），其后依次为：

| 列 | 字段 | 说明 |
|---|---|---|
| 8 | `git_detected` | `1` 读到 git 工作树与 HEAD |
| 9 | `head` | 完整提交哈希；未检出为空 |
| 10 | `branch` | 分支名；detached HEAD 为空 |
| 11 | `dirty_tracked` | 已跟踪文件改动数 |
| 12 | `untracked` | 未跟踪文件数（逐文件） |
| 13 | `linked_worktree` | `1` 为 `git worktree add` 挂出的工作树 |
| 14 | `dirty` | `dirty_tracked + untracked > 0` |
| 15 | `dirty_known` | `0` 时第 11、12、14 列均为**未知** |
| 16 | `git_reason` | 失败原因或补充说明（如 `detached HEAD`） |
| 17 | 指纹前 16 位 | 完整值走 `format: "json"` |
| 18 | `scope` | 恒为 `indexed_files` |

> **契约变更**：0.2.0 起 list TSV 由 7 列扩为 18 列。按列号解析的旧消费方需要更新；按 JSON 字段名读取的不受影响。

**`compare_trees`** 对比两棵**已经挂载**的树，任意一棵未挂载时报错 `project not mounted: <path>`：

```json
{"path_a":"/abs/tree-a","path_b":"/abs/tree-b","max_items":20}
```

对比基于双方已索引文件的 `(相对路径, blake3)`，结果包括 `identical`、`fingerprint_a/b`、`only_a`、`only_b`、`differ`（路径按字典序排列，最多 `max_items` 条，默认 20，最大 200），以及不受截断影响的 `only_a_total`、`only_b_total`、`differ_total`、`same_total` 和 `truncated` 标记。它同时回显双方的 git 身份 `git_a`、`git_b`。`scope=indexed_files`，未索引的文件不参与对比。compact 正文如下：

```text
# compare_trees identical=0 same=186 differ=1 only_a=0 only_b=0 truncated=0
# scope=indexed_files a_fingerprint=4650c16f61d81db3… a_head=a2e28b4283c887ed676cfd81fdb8ab17306d2d82 a_dirty=0 b_fingerprint=7177183f085b185b… b_head=- b_dirty=?
D	controller/relay.go
```

第二行给出双方指纹前缀、HEAD 与 dirty 三态（`1` 有改动、`0` 干净、`?` 未知——无 git 或 `git status` 失败），HEAD 读不到时写 `-`。数据行的前缀中，`A` 表示只在 A 中存在，`B` 表示只在 B 中存在，`D` 表示两边都有但内容不同；路径中的反斜杠、制表、回车、换行会转义为 `\\`、`\t`、`\r`、`\n`，保证一个差异恰好一行。

**快照一致性**：为避免两棵树交叉加锁造成死锁，`compare_trees` 逐棵取快照、取完即释放读锁。代价是两份快照不在同一时刻：若取 B 期间 A 被自动同步改动，结果会混合两个时间点。此时 `snapshot_consistent=false`，`snapshot_note` 说明原因，应重试；compact 也会追加一行同名警告。它不证明磁盘内容与索引实时一致，必要时先手动同步。

### 产物溯源 inspect_artifact

`inspect_artifact` 回答"这个二进制是用哪棵源码树的哪个提交构建的"。它只读打开产物，计算大小、流式 sha256、按魔数识别 ELF / Mach-O / PE，并自行解析 Go 1.18+ 的 buildinfo（`go version`、主模块、`vcs.revision`、`vcs.time`、`vcs.modified`）。再对 `candidates`（最多 32 个目录，无需先挂载）读取 git HEAD 与工作区状态，HEAD 等于 `vcs.revision` 的第一个候选写入 `matched_tree`，命中多个时在 `notes` 中全部列出。工具**不执行产物**，不调用 go 工具链，不访问网络或 docker。产物必须为普通文件；扫描硬上限为 2 GiB，超限时不做哈希或 buildinfo 扫描，`format="unknown"`、`sha256=""`、`found=false`，并在 `notes` 明确说明扫描与 sha256 已跳过（不是空文件的哈希）。哈希、大小与 buildinfo 均取自同一次读取的字节流；这不保证读取期间被原地改写的文件具有原子快照。

```json
{"artifact_path":"/abs/new-api","candidates":["/abs/trees/baseline","/abs/trees/fixed"],"format":"json"}
```

匹配仅说明自报提交一致，不证明源码树是产物的实际构建来源。

compact 首行形如 `# inspect_artifact format=elf size=N sha256=<前16位> go=1 go_version="go1.26.10" vcs_revision="<前12位>" vcs_modified="false" matched_tree="/abs/trees/baseline"`，随后每个候选一行 `match\tdirty\thead前12\tpath`（`match` 取 `head`、`none` 或 `no_git`；`dirty` 取 `1`、`0` 或 `?`，`?` 表示候选的 Git 脏状态未知（例如 status 失败或存在隐藏改动的 index 标记）），最后是 `note\t...` 行。JSON 中每个候选另有 `dirty_counts_known` 与 `git_reason`。JSON 给出完整值。

**能证明**：二进制自报的提交与某棵候选树的 HEAD 一致，即该产物声称由这个提交构建。

**不能证明**：

- `vcs.modified=true`：构建时工作区有未提交改动，HEAD 匹配不代表源码逐字节一致；
- 候选树自身 dirty：HEAD 相同，但当前工作区内容已经偏离该提交；
- `-buildvcs=false` 或在无 `.git` 的目录中构建：没有 `vcs.revision`，此时 `matched_tree` 恒为空串，工具不做任何猜测匹配，只能比对依赖或做可复现构建；
- 构建参数不同（`-ldflags`、`-tags`、`CGO_ENABLED`、工具链版本）：同一提交也会得到不同的二进制；
- buildinfo 是二进制自报信息，可以被篡改，它不是签名。每次匹配都会在 `notes` 固定提示此风险，建议通过可复现构建和 sha256 再确认。畸形或重复的 `vcs.revision` 设置会被忽略并说明原因，禁止拿多余字段或无效哈希匹配候选。

旧版（Go 1.17 及更早）的指针式 buildinfo 不解析，会在 `notes` 中报告 `legacy buildinfo format not supported`。

需要逐字节确认时，推荐按以下流程手工比对：

1. **取产物（由用户完成）**：例如 `docker cp <容器>:/app/new-api ./new-api`。本工具不访问容器。
2. **定位候选**：用 `inspect_artifact` 找到 `matched_tree`，确认 `vcs_modified="false"` 且该候选的 dirty 为 `0`（不是 `?`——`?` 表示读不到脏状态，不能当作干净；工具会在 `notes` 中单独提示）。
3. **同参数重建**：在该候选树上使用相同 Go 版本（`go_version`）、`-trimpath`、相同 `-ldflags` / `-tags` / `CGO_ENABLED` / `GOOS` / `GOARCH` 重新构建。可用 `go version -m` 查看原产物记录的 build 设置。
4. **sha256 对比**：再次调用 `inspect_artifact`，或执行 `sha256sum`，比较两个产物的 `sha256`。相同才说明逐字节一致；不同则说明构建参数或源码仍有差异。

<a name="terminal"></a>

## 终端界面

```sh
codeidx-tui
```

npm 安装后直接运行上面的命令；从源码构建时运行 `./target/release/codeidx-tui`。Windows PowerShell 中为 `.\target\release\codeidx-tui.exe`。输入项目路径并按 <kbd>Enter</kbd> 挂载。用 <kbd>F1</kbd> 至 <kbd>F5</kbd> 切换仓库概览、搜索、文件大纲、LSP 和项目列表。在搜索页输入关键词并按 <kbd>Enter</kbd>，再用方向键选中符号，按 <kbd>Enter</kbd> 查看源码。按 <kbd>F6</kbd> 打开调用链，使用方向键移动和展开或折叠，按 <kbd>Enter</kbd> 查看选中定义。按 <kbd>?</kbd> 查看按键。

在随仓示例项目中搜索 `unicorn_marker_fn`，得到以下结果（节选）。

```text
Search · keyword
Query: unicorn_marker_fn

File          Lines  Symbol
src/lib.rs    27–32  unicorn_marker_fn
src/main.rs    4–6   —
src/main.rs    7–12  main
```

<a name="benchmark"></a>

## 一个真实仓库的 Token 实测

在同一匿名仓库中关闭向量索引，单次挂载用时 **399 ms**，索引了 **187 个文件、4,821 个符号**。表中只统计 MCP 正文，以 `o200k_base` 实际分词。

| 场景 | 旧版 | 当前紧凑格式 |
|---|---:|---:|
| RepoMap，两版均返回 3,847 个符号 | 47,076 | **24,360（省 48.3%）** |
| 单文件大纲，两版均返回 47 个符号 | 923 | **723（省 21.7%）** |
| 7 次关键词搜索，共 160 条命中 | 8,312 | **7,231（省 13.0%，仅为此前去重原型样本）** |

本轮在本地 release fork 与未修改基线间进行了三轮 MCP stdio 对比。数据集为 76 个 Rust 文件、约 19.1k 行，向量检索关闭；这是小型回归样本，不替代大仓吞吐、冷缓存或跨平台验收。样本中显式 `dedup_lines: true` 将搜索响应从 fork 默认的 1,360 bytes 降到 1,061 bytes（约少 22%）；路径前缀和深度筛选 RepoMap 输出约 15.9 KB。完整数据和误差范围见 [`docs/benchmark-local.md`](docs/benchmark-local.md)。

<a name="languages"></a>

## 语言与平台

Tree-sitter 支持 Rust、Python、TypeScript、JavaScript、Go、Java、C、C++、C#、Kotlin、Dart、PHP、HTML 和 GDScript。HTML 索引带显式 `id` 的元素。PHP 索引常见声明与静态可识别引用。

**Godot 4 GDScript（`.gd`）**：可搜索、读取和列出 `class_name` 声明、内部类、函数（含 `_init`）、成员变量、常量、信号、枚举和枚举项。`trace_calls` 可沿当前脚本或内部类中能唯一定位的 `foo()`、`self.foo()` 双向追踪；不会把其他脚本的同名函数、动态接收者、字符串 `call()` 或信号连接当作已确认的调用。暂不解析跨脚本继承、场景和资源，也未接入 Godot LSP；`lsp_*` 会明确报告未配置。示例见 [player.gd](tests/fixtures/gdscript-project/player.gd)。

LSP 根据本机 `PATH` 查找外部服务器。Rust、Python 和 Go 已做端到端验证。Linux 和 Windows MSVC 的 MCP 已通过原生运行检查。Windows 的交互式终端界面和 macOS 的运行验收仍待验证；Ubuntu 22.04/npm 双 macOS 架构包处于本地实现及原生 CI 验收阶段，尚未发布。构建细节见[兼容性说明](docs/COMPAT.md)。

## 从源码构建精简版

默认构建包含向量检索。只需要 FTS5 关键词检索时，在仓库根目录运行以下命令，生成 `target/release/codeidx-mcp` 和 `target/release/codeidx-tui`。

```sh
cargo build --release --no-default-features
```

精简版省去向量索引、嵌入模型和 RRF 混合排序。`search_code` 的 `vector` 和 `hybrid` 请求会执行 `keyword`，并回显 `degraded=true` 及 `degraded_reason`。`mount_project` 收到 `enable_vector=true` 时仍正常挂载，回显 `vector=false`、`vector_degraded=true` 及 `vector_degraded_reason`。

Linux x86_64 本机实测。复用本地 Cargo 下载缓存，清空各自的 release 产物后串行执行 `cargo build --offline --release`，精简版追加 `--no-default-features`。依赖数按 `cargo tree --offline -e normal --prefix none | sort -u | wc -l` 统计，精简版同样关闭默认特性。

| 构建 | `codeidx-mcp` 字节数 | 普通依赖树去重行数 | Release 构建耗时 |
|---|---:|---:|---:|
| 默认 | 68,614,024 | 258 | 169.632 秒 |
| 精简 | 32,180,344 | 163 | 97.336 秒 |
| 变化 | −53.1% | −36.8% | −42.6% |

剩下的 30 MB 主要是各语言的 tree-sitter 语法和内置 SQLite，与向量检索无关，关闭特性不会再降。

精简版降级行为可用以下命令验证。

```sh
node scripts/bb_no_vector.mjs target/release/codeidx-mcp
```

## 开发与验证

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

- [架构与协议](ARCHITECTURE.md)
- [验收步骤](docs/ACCEPTANCE.md)
- [问题反馈](https://github.com/Thatgfsj-little/codeidx/issues)

## 许可证

[GPL-3.0-or-later](LICENSE)

[↑ 回到顶部](#readme-top)
