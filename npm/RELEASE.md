# Publishing Codeidx on npm

## 发布流程

从 v0.2.2 起由 CI 自动发布：

1. 把 `Cargo.toml` 的 workspace 版本、`npm/launcher/package.json` 的 `version` 与其 `optionalDependencies` 里各平台子包的版本改成同一个新版本。运行 `cargo metadata --format-version 1` 更新 `Cargo.lock`，检查仅工作区包版本变化，一并合入 `main`。
2. 在 `main` 上打标签并推送：`git tag vX.Y.Z && git push little vX.Y.Z`。
3. `Build npm release artifacts` 工作流在三个平台上构建、冒烟、打包；三平台全部通过后，`publish` job 才会运行。它先校验标签与 launcher 版本一致、四个 tarball（一个启动器、三个平台包）都在，然后**先发平台子包、最后发 launcher**。已发布过的版本会跳过，所以失败后可以直接重跑。

手动触发（workflow_dispatch）只构建、不发布，可用来在打标签前预演。

仓库 Secrets 需要 `NPM_TOKEN`（npm Automation token，可绕过 2FA）。不要把 token 写进仓库或命令行参数。

## 平台与基线

| 平台 | 构建机 | 运行要求 |
|---|---|---|
| Linux x64 | ubuntu-24.04 | glibc 2.39 及以上（Ubuntu 24.04+、Debian 13+、Fedora 40+） |
| Windows x64 | windows-latest（MSVC） | — |
| macOS Apple Silicon | macos-latest | — |
| macOS Intel | 暂无 | 从源码构建（见 README）|

## 为什么不是 glibc 2.35、为什么没有 Intel Mac

向量检索依赖的 ONNX Runtime 来自 ort-sys 下载的 pyke 预编译静态库：

- Linux 版用较新的工具链构建，引用 `__isoc23_*` 与 GCC 13 的 libstdc++ 符号，在 ubuntu-22.04（glibc 2.35）上链接失败，所以构建机定为 ubuntu-24.04。v0.1.0 线上的 Linux 包实际也是在 24.04 上构建的。
- pyke 不提供 `x86_64-apple-darwin` 的预编译库（`no prebuilt binaries available for target x86_64-apple-darwin`）。要支持 Intel Mac，需要在 CI 里从源码编译 ONNX Runtime 并通过 `ORT_LIB_LOCATION` 交给 ort-sys，见 [#4](https://github.com/Thatgfsj-little/codeidx/issues/4)。
