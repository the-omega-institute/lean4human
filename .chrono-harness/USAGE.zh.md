# 使用说明

[English](USAGE.md) · **简体中文**

在仓库根目录运行 `mise trust` 和 `mise run harness-setup`。安装器使用 `tool_versions` 中指定的发行版本，为其余工具按公开发布时间选择最新正式版，并校验当前平台的 SHA-256。安装通道适用于任意分支与直接检出的提交。Rust 和 Verus 使用模板登记的配套版本。安装成功后取得的版本和 Linux、macOS SHA-256 存在 `.chrono-harness/state/tool-selection/versions.toml`。检出中的 `.config/mise/conf.d/selected-chrono-harness.toml` 为 mise 提供对应的下载地址。读取 GitHub 分页失败时，安装器退出并保留上次成功的选版。

### 更新上游模板

Lean4Human 从 Chrono App Template 的 dev 分支更新。Copier 根据 `template-answers.yml` 管理工具选择。本仓维护自己的[应用文件登记](FILEMAP.json)。[上游模板](https://github.com/ChronoAIProject/chrono-app-template)

从应用的最新 `dev` 创建 integration 分支，在该分支执行下面的命令。合并时核对本仓的仓库绑定、必需的 `check`、双语内容与 npm/Cargo 依赖更新。执行首次设置并通过 PR 验收后，使用 merge commit 合入，后续更新即可复用共同的 Git 历史。

```sh
git fetch --no-tags https://github.com/ChronoAIProject/chrono-app-template.git dev
git merge --no-ff FETCH_HEAD
mise run harness-setup
```

### 保存各工具的版本选择

首次准备完成后，在干净的 Git 工作区运行 Copier 更新。下面的命令把仓库默认值设为最新测试版，让 `chrono-pr` 跟随最新正式版，并把 `chrono-diagnostics` 固定到 `v0.1.0`。其余已选工具跟随仓库默认值。

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: \
  --answers-file .chrono-harness/template-answers.yml \
  -d tool_install_channels=preview \
  -d 'tool_versions={"chrono-pr":"stable","chrono-diagnostics":"v0.1.0"}'
mise run harness-setup
```

把 Copier 更新的答案和生成文件一并提交，其他检出和 CI 就会使用相同的选择。`tool_versions` 的键是工具命令名，每个值都可以是 `stable`、`preview` 或精确的发行标签。`tool_install_channels` 还支持 `pinned`，用来读取仓库的固定配方。[固定配方](../.config/mise/conf.d/chrono-harness.toml)

要临时让全部已选组织工具跟随最新测试版，在仓库根目录运行 `CHRONO_TOOL_CHANNEL=preview mise run harness-setup`。下次运行普通的 `mise run harness-setup` 会再次采用保存的逐工具选择和仓库默认值。`CHRONO_TOOL_CHANNEL` 也接受 `stable` 或完整标签；每个已选工具都须提供对应发行。用 `mise current` 查看实际安装的版本。

在 mise 配置的 `[settings]` 中设置 `disable_tools = ["http:chrono-cache"]` 可停用对应工具，再次运行安装即生效。

首次准备宿主使用 Git、mise 和系统命令。模板会从 origin 识别 GitHub 仓库及其默认分支，再用本次核验过的 `chrono-host-bootstrap` 执行 `prepare-template`。若用户禁用该工具，首次准备仍会从随附配方临时安装一份，校验摘要并在用完后删除。

本仓默认接纳全部上游规则，可在 `.chrono-harness/rules.json` 按 ID 选择。根目录的工作指南默认使用简体中文。[简体中文工作指南](../CLAUDE.md) · [英文版](../CLAUDE.en.md)

用 `mise exec -- chrono-pr pr-reminders` 查看本地提醒，再运行 `mise exec -- chrono-pr pr-status --pr NUMBER --head-sha SHA` 查询 GitHub。

chrono-pr 的仓库和目标分支来自 origin。平台提供的事件或 Git 远端 HEAD 决定默认分支。PR 查询的必需检查与时限可在 `.chrono-harness/pr-policy.json` 配置。

新建 GitHub Issue 即可使用随仓路线图。默认的 Issue 和里程碑工作流跟随本仓默认分支；登记 `.chrono-harness/release.json` 的 `version` 后，路线图可按该版本归集事项。

本地检查使用 runner 保管原件的仓库，可在首次 setup 并提交宿主配置后，从仓库根目录运行以下命令。选装后再次运行 `mise run harness-setup`，将生成的宿主保留策略提交到仓库。

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: --answers-file .chrono-harness/template-answers.yml -d local_check_retention=true
```

若最后一次成功的本地完整检查报告也应到期，在同一条命令加上 `-d 'expire_local_check_slots=[".chrono-harness/state/collection/check.json"]'`，将示例路径换成本仓登记的实际报告路径。默认列表为空。需要长期使用的结果应在窗口内转入持久存储。

<a id="rust-verus"></a>

## Rust 业务验证

列表处理函数把已排序的记录和页长传给 `api/src/pagination.rs`。`verify.pagination` 证明函数按页长保留输入前缀，仅在前缀非空且还有记录时返回末项下标。页长为零时返回空页和空游标。讨论区话题和评论传入页长 20，从返回的下标取得记录 ID。MongoDB 查询顺序和 HTTP 响应由 API 行为测试验收。修改 Rust 业务时，先写明业务契约，再把生产函数、Verus 操作和受影响的测试登记在 FILEMAP 和 projects 中。运行 `mise exec -- chrono-harness check` 检查已提交的候选。

服务账号授权复用已登记的 `verify.proxy-condition` 操作和 `api/src/permissions/decision.rs` 中的生产函数。证明覆盖个人管理员判定、候选与版本要求、更新一项账号记录。证明以站点已验证 NyxID 签名、防重放与委托查询结果、按同一动作和主体查询策略、以及以 MongoDB 版本条件写入为前提。HTTP 测试覆盖这些边界。

## 依赖更新

模板每天检查 GitHub Actions、网页 npm 包（含 Assistant SDK 标签）和 API 的 Cargo 依赖，更新目标是仓库当前的默认分支。在 GitHub 仓库设置中开启 **Allow auto-merge**，并为该分支指定实际 PR 状态检查为必需，Dependabot PR 便会在检查通过后自动合并。

应用工作流默认跳过 Harness 安装验收。需要核对 Linux x64 和 macOS arm64 上的安装时，将仓库的 Actions 变量 `CHRONO_TEMPLATE_SETUP_CI` 设为 `true`。启用后，两个平台都成功才能通过应用的汇总检查。Dependabot 分别更新已固定的 host-bootstrap、PR 客户端和发行核验 Action。

在新仓运行首次 `mise run harness-setup`，提交生成的仓库和分支设置，再调整依赖更新。Copier 的 `dependabot_updates` 接受原生 v2 更新列表。每项使用 `package-ecosystem`、`directory` 或 `directories` 和 `schedule`；例如将现有 `schedule.interval` 从 `daily` 改为 `weekly`。将你要采用的完整列表写入一个 YAML 数据文件，顶层字段为 `dependabot_updates`，然后运行：

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: --answers-file .chrono-harness/template-answers.yml --data-file updates.yml
```

要保留依赖更新 PR 并手动合并，在数据文件中设置 `dependabot_auto_merge: false`。要停用定期版本更新，设置 `dependabot_updates: []`。检查并提交生成的 `.github/dependabot.yml`、`.github/workflows/dependabot-auto-merge.yml` 和模板答案的变更。GitHub 的安全更新可在仓库设置中单独管理。
