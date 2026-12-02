# Publishing Codeidx on npm

The first npm version is `0.1.0`. Build from the release commit on main. Do not repoint the existing Git tag.

1. Run the **Build npm release artifacts** workflow from the chosen commit. Download all four platform artifacts and verify the five tarballs (four native packages and the launcher). This build does not publish and does not need an npm credential.
2. Sign in to npm using your normal secure login method. Check `npm whoami` and verify write access to the `@thatgfsj` scope. When using a token, keep it outside the repository and out of shell arguments.
3. Publish the platform packages first, then the launcher. Do not publish the launcher unless all four native packages passed verification and publication.

```sh
npm publish thatgfsj-codeidx-linux-x64-0.1.0.tgz --access public
npm publish thatgfsj-codeidx-win32-x64-0.1.0.tgz --access public
npm publish thatgfsj-codeidx-darwin-arm64-0.1.0.tgz --access public
npm publish thatgfsj-codeidx-darwin-x64-0.1.0.tgz --access public
npm publish thatgfsj-codeidx-0.1.0.tgz --access public
```

Check the public version with `npm view @thatgfsj/codeidx@0.1.0`. On each supported platform, install with optional dependencies enabled and verify both commands. The release workflow targets Ubuntu 22.04 (glibc 2.35 baseline), Windows x64 MSVC, macOS Apple Silicon (arm64), and macOS Intel (x64). The current published Linux package remains built against Ubuntu 24.04 (glibc 2.39) until the new artifact set passes the platform workflow. For other hosts, build from source. For MCP, configure the installed executable as `codeidx-mcp`, with no arguments.
