# 安装与源码更新

## macOS 源码预览版

使用 Apple Silicon Mac，安装 Xcode Command Line Tools、Node.js 24（含 npm）及 Rust 1.98 或更高版本。在发布仓库的 `main` 分支根目录执行以下命令。BETA.9 标签仍是原来的 Windows 版本。

```sh
npm ci
npm run build:installer
open target/release/bundle/macos/Hanaloom.app
```

可将生成的 `Hanaloom.app` 拖入「应用程序」。默认使用本机临时签名，未经 Apple 公证。升级时请先退出应用，再用新构建替换旧应用。数据保存在 `~/Library/Application Support/cn.hanaloom.desktop/`，模型服务密钥保存在登录钥匙串。

从 Finder 启动时，应用会额外检查 Homebrew 默认目录、`~/.local/bin` 和 `~/.volta/bin`。请提前安装 Node.js 和 npm。部分 Agent 的平台包或权限模式可能不可用。外部 MCP 服务、内置浏览器、桌面操控、离线听写、托盘后台运行和应用内更新目前仅在 Windows 提供。尚未验证 Intel Mac。

## Windows 安装

从 [Hanaloom BETA.9 发布页](https://github.com/xiaoyeuzixi/Hanaloom/releases/tag/v0.1.0-BETA.9)下载 Windows x64 安装包 `Hanaloom_0.1.0-BETA.9_x64-setup.exe`，运行后会安装到当前 Windows 用户的目录。

已安装官方版的用户可以在「设置 → 外观与更新」中检查更新。手动升级时，请先保存工作并退出 Hanaloom，直接运行新版安装包即可保留原有项目、会话和设置。

**升级前请先备份重要数据。** 从 BETA.4 或更早的版本升级时，应用首次打开旧数据库，会在同一目录生成并校验 `.bak` 备份，然后升级数据库格式。旧版程序无法直接打开升级后的数据库。项目文件请另外备份。

安装后可在「设置 → 外观与更新」展开「当前版本更新内容」，离线回看本版说明。从 BETA.5 起，检查到新版本后，下载前即可阅读对应语言的更新说明。

## 核对下载

将安装程序和同一版本的 `SHA256SUMS.txt` 下载到同一目录，在该目录打开 PowerShell。

```powershell
$file = 'Hanaloom_0.1.0-BETA.9_x64-setup.exe'
$expected = ((Get-Content -LiteralPath .\SHA256SUMS.txt -Raw).Trim() -split '\s+')[0]
if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $expected) {
    throw '校验失败，请停止安装并重新从 GitHub 发布页下载。'
}
```

核对通过后运行安装程序。当前安装包未使用 Windows Authenticode 发布者证书，Windows 可能提示未知发布者。应用内更新另行验证发布签名与版本号。

## 使用和更新

应用内的「设置 → 外观与更新」显示当前版本。下载更新后，等待正在运行的任务结束，保存手头的工作，再确认安装并重启。卸载界面提供应用数据的保留或清理选项，默认保留。

刚安装后可在右上角问号中查看使用指南。首次接入模型时先选择 CLI，再按该工具支持的方式登录或配置服务。用量和模型费用由你选择的服务决定。

需要中英文听写时，打开「设置 → 外观与更新 → 语音输入」，下载约 136 MiB 的可选语音包。校验完成后，发送键左侧才会出现麦克风。未下载、下载中或移除后，输入框都会隐藏麦克风。

### 安装 Agent 工具

在「设置 → Agent 工具」中选择需要的工具并点击「安装」。Windows x64 会先检查本机的 Node.js 24 或更高版本及 npm。缺少组件、版本过低或启动验证失败时，Hanaloom 会从 [Node.js 官方站点](https://nodejs.org/dist/v24.24.0/) 下载 Windows x64 便携版（约 36 MiB），核对内置的 [SHA-256 校验值](https://nodejs.org/dist/v24.24.0/SHASUMS256.txt)，再验证 Node.js 和 npm 能否启动。

这份环境仅供 Hanaloom 使用，保存在当前用户的应用数据目录。后续安装其他 Agent 和准备浏览器组件时可复用，不会修改系统 PATH 或覆盖电脑上已有的 Node.js。可以在安装过程中取消。已安装的工具若缺少运行环境，可点击「安装兼容版本」重新准备。

ZCode 还需要官方 Windows 桌面版。没有安装时，Hanaloom 会尝试通过 WinGet 获取。各工具自己的账号、授权和模型服务仍需按需配置。自行从源码构建时仍需准备下面列出的开发环境。

### 遇到问题

- **Agent 工具下载失败**。确认可以访问 `nodejs.org` 和 `registry.npmjs.org`，并检查磁盘空间和应用数据目录的写入权限，然后重新安装。校验失败时不会启用本次下载。
- **没有显示主窗口**。检查系统托盘和 WebView2 运行时。安装或升级前先正常退出已打开的 Hanaloom。
- **更新通道尚未开放**。自行编译的版本默认不包含发布公钥。安装官方包后即可使用应用内更新。
- **检查或下载失败**。确认 GitHub Releases、GitHub API 和发布文件下载站点可访问，稍后重试。也可以手动下载同一发布页的安装包与校验文件。
- **安装被拦截**。保存正在编辑的内容、完成或停止正在运行的任务，再回到主窗口确认。不要强行删除正在使用的安装目录。

## 从源码构建 Windows 版

准备 Git、Node.js 24、Rust 1.98 或更高版本的 MSVC 工具链、Visual Studio Build Tools 的 C++ 桌面工作负载及 Windows WebView2。使用 Git 克隆发布仓库后，先查看工作区并获取标签。

```powershell
git status --short
git fetch --tags origin
git tag --list
```

阅读目标版本的说明。工作区有编辑时，先提交或另存，再检出所需标签。把下面的 `vX.Y.Z` 换成发布页上的版本。

```powershell
git switch --detach vX.Y.Z
npm ci
npm run build:installer
```

在 `target/release/bundle/nsis/` 找到本机生成的安装包。设置了 `CARGO_TARGET_DIR` 时，安装包位于该目标目录下。自行构建的版本可以手动安装。官方更新通道使用发布方的公钥与签名资产。
