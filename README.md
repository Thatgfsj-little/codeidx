<a name="readme-top"></a>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Thatgfsj-little/codeidx/main/.github/assets/banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Thatgfsj-little/codeidx/main/.github/assets/banner-light.svg">
    <img src="https://raw.githubusercontent.com/Thatgfsj-little/codeidx/main/.github/assets/banner-light.svg" alt="Codeidx 本地代码索引，提供 MCP 和终端界面" width="860">
  </picture>
</p>

<h1 align="center">codeidx</h1>

<p align="center"><strong>本地代码索引：通过 MCP 或终端查找符号与源码。</strong></p>

| 构建 | `codeidx-mcp` 字节数 | 普通依赖树去重行数 | Release 构建耗时 |
|:---|---:|---:|---:|
| 默认 | 68,614,024 | 258 | 169.632 秒 |
| 精简 | 32,180,344 | 163 | 97.336 秒 |
| 变化 | **−53.1%** | **−36.8%** | **−42.6%** |

## 使用

**终端**：运行 `codeidx-tui`，输入项目路径并回车。按 `F2` 搜索，选中结果后回车查看源码。

**MCP**：在支持 stdio 的客户端中添加以下配置：

```json
{
  "mcpServers": {
    "codeidx": { "command": "codeidx-mcp" }
  }
}
```

让 AI 试试：「用 codeidx 挂载当前项目，找到 `parse_config` 的实现并列出调用它的函数。」

## 安装

需要 Node.js 20 或更高版本。

```sh
npm install -g @thatgfsj/codeidx
```

[↑ 回到顶部](#readme-top)