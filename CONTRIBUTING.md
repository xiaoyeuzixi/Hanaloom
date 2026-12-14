# 参与 Hanaloom 开发

欢迎提交代码、补充测试、改进界面和文档。还没写过 Rust 也可以从复现问题、完善中文说明或检查键盘操作开始。

## 提交改动

1. 搜索已有的 [Issue](https://github.com/xiaoyeuzixi/Hanaloom/issues)。修复明确的小问题可以直接提交 PR。涉及数据格式、权限、更新、内置提示词或跨模块改动时，请先讨论目标和兼容性。**内置提示词、工具说明和主持人职责的改动需要维护者事先同意**。
2. Fork 本仓库，在自己的仓库中从 `main` 创建分支。按 [安装文档](INSTALL.md) 准备 Windows 环境。

   ```powershell
   git clone https://github.com/YOUR-USERNAME/Hanaloom.git
   Set-Location Hanaloom
   git remote add upstream https://github.com/xiaoyeuzixi/Hanaloom.git
   git switch -c fix/describe-the-change
   npm ci
   ```

3. 一次解决一个明确问题。修复缺陷时附上可以复现它的测试。改动 UI 时检查浅色和深色主题、窄窗口、键盘焦点及错误提示。
4. 检查 `git diff`，只暂存本次改动的文件。提交后运行 `git push -u origin HEAD`，在 GitHub 上向本仓库的 `main` 发起 Pull Request。

## 本地检查

```powershell
npm run check
npm run check:release-version
npm run test:history
npm run test:models
npm run types:check
npm run build:web
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

修改 Rust 数据契约后先运行 `npm run types:generate`，将生成结果与源文件一并提交。修改网页预览时，还可以在准备好 Playwright Core 和匹配的 Chromium 后设置 `HANALOOM_PLAYWRIGHT_DRIVER` 为模块绝对路径，运行 `npm run test:preview`。未配置驱动时，该用例会标记为跳过。

提交前用 `git diff --cached --check` 检查空白字符。请使用虚构输入和临时目录，避免把密钥、可识别的聊天记录、电脑用户名和私人服务地址放进代码、日志或截图。

## 审查和合并

PR 会触发 Windows 自动检查。自动检查不使用模型账号和发布签名材料。维护者会逐项核对提交记录、代码差异、兼容性、权限影响和回归测试，必要时在独立环境复现。**仓库所有者明确同意当前提交后才能合并**。如果审查后又推送了新提交，需要重新核对并确认。合并到 `main` 后，相关改动会同步进后续开发版本。安装包另行发布。

提出修改意见时请说明影响、复现方法或可验证的替代方案。欢迎不同观点，避免针对个人的攻击、骚扰和披露他人隐私。安全问题请按 [安全报告说明](SECURITY.md) 私下提交。

请确保你有权提交相关代码。除已标明的第三方材料外，贡献按本项目的 [MIT 许可证](LICENSE) 提供。添加第三方依赖或素材时，请注明来源、版本和许可并保留所需声明。
