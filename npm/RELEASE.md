# Publishing Codeidx on npm

## 发布流程

v0.2.2 及以后的版本由 CI 自动发布。将 Cargo.toml 版本号提升后，在 GitHub 上打标签（`git tag vX.Y.Z && git push --tags`），CI 会在三平台构建、验证、自动发布到 npm。

发布步骤的权限要求：

- Cargo.toml 版本号与标签一致
- npm registry 有效的 `NPM_TOKEN` 配进 Secrets（发布端自动从 CI Secrets 读取）

## 平台与基线

| 平台 | 预编译方式 | 基线 |
|---|---|---|
| Linux x64 | 预编译（Ubuntu 24.04 / GCC 13 / glibc 2.39） | glibc 2.39，即 Ubuntu 24.04、Debian 13、Fedora 40+ |
| Windows x64 | 预编译（MSVC 2022） | 仅依赖 Win32 API，不特殊要求 |
| macOS Apple Silicon | 预编译（macOS latest runner） | macOS 11.0+ |
| **Darwin x64（Intel Mac）** | **无预编译** | **从源码构建** |
| 其他 | 无 | 从源码构建 |

## 历史与变更

v0.1.0 时，Linux 包曾声称 glibc 2.35 基线但实际 CI 在 ubuntu-22.04 上一直失败（ORT 预编译库引用更新的符号）。v0.2.2 起改为：
- Linux 构建在 ubuntu-24.04，glibc 2.39 基线
- Mac 四平台都改为 CI 自动编译发布，不再需要手动干预
- 验证通过自动推送到 npm，无需手动命令

Intel Mac 用户若需要预编译包，当前需自己从源码构建 ORT 并编译引擎。