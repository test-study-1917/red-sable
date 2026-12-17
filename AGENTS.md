# Repository Guidelines

## Red Sable 仓库规范

### 项目结构

- SvelteKit 路由放在 `src/routes/`，功能组件放在 `src/lib/features/`，共享逻辑放在 `src/lib/`。翻译文件在 `src/locales/`，公开静态资源在 `static/`。
- Rust 核心与 WASM 绑定在 `crates/`，桌面端入口在 `src-tauri/` 和 `electron/`。
- 修改 `crates/sable-core/src/protocol.rs` 后，运行 `mise run generate:types` 并一并提交生成的 `src/generated/protocol.ts`。用 `mise run check:types` 检查两者是否同步。

### 本地开发与构建

在仓库根目录运行：

```bash
mise install       # 安装项目指定的工具链
mise run setup     # 安装依赖和 Git 钩子
mise run dev       # 启动 SvelteKit 开发服务器
pnpm build         # 编译发布版 WASM 并构建 Web 应用
pnpm preview       # 本地预览构建结果
```

### 代码风格与命名

Svelte 组件用 PascalCase（如 `LoginForm.svelte`），TypeScript 模块沿用所在目录的命名方式。前端代码按 Oxfmt 配置使用两空格缩进、单引号和 100 列行宽。用 `pnpm fmt:check` 检查格式，`pnpm lint` 和 `pnpm stylelint` 分别检查脚本和样式，`pnpm check` 检查 Svelte 和 TypeScript 类型。

### 测试

- 为变更的行为补充测试。Vitest 测试与实现放在同一目录，命名为 `*.test.ts`；需要真实浏览器的测试用 `*.browser.test.ts`。运行 `pnpm test`，或用 `pnpm exec vitest run src/hooks.client.test.ts` 只运行指定文件。
- 运行 `pnpm test:coverage` 检查覆盖率。行、函数、分支和语句覆盖率各自不得低于 46%。
- Playwright 端到端测试放在 `tests/e2e/*.spec.ts`，用 `pnpm test:e2e` 运行。

### 提交与拉取请求

参考近期提交，用 `类型(范围): 摘要` 说明改动，例如 `fix(call): 重连时保留通话成员`。每次提交的 DCO 签署信息须与作者一致。

提交 PR 前运行 `mise run ci` 和 `pnpm test:e2e`。按 [PR 模板](.github/PULL_REQUEST_TEMPLATE.md) 说明改动和原因，用 `Fixes #123` 关联问题，注明对存储、认证或原生能力的影响，并更新相关文档。面向用户的改动需用 `pnpm run document-change` 在 `.changeset/` 添加发布说明。

向上游 Sable 投稿时遵守 [贡献政策](CONTRIBUTING.md#ai-generated-content)：上游不接受包含或衍生自 AI 生成内容的贡献。

## Lefthook 检查

- 改完代码、交给用户提交前，按 `.lefthook.yml` 对本次改动运行适用的检查，包含测试文件。TypeScript 和 Svelte 文件必须通过 `pnpm exec oxlint --type-aware`；普通 lint 和功能测试不能替代这项检查。
- 文件尚未暂存时，用 `mise exec -- lefthook run pre-commit --no-stage-fixed --file "文件路径"`，多个文件重复传入 `--file`。默认命令只检查暂存文件。检查可能自动改写文件，运行后复核差异，保留用户已有改动。
- 修复本次改动引入的问题并复查。若检查未能通过，说明失败项和原因，不要用 `--no-verify` 跳过检查或擅自放宽规则。
- 用户授权提交时，用 `git commit -s` 添加 DCO 签署声明（`Signed-off-by`）。推送时须通过 `pre-push` 的 Svelte 检查，警告也会阻止推送。
