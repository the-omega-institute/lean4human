# 使用说明

[English](USAGE.md) · **简体中文**

在仓库根目录运行 `mise trust` 和 `mise run harness-setup`。默认的 `pinned` 策略从[已提交的 mise 配方](../.config/mise/conf.d/chrono-harness.toml)读取版本和当前平台的 SHA-256。干净 CI 安装同一组工具。临时试用其他通道后，再执行默认安装即可恢复仓库固定的选版。

### 提交第一张配置 PR

新仓只有一个无父提交时，在检出根目录完成设置，然后以远端默认分支为起点建立第一棵集成工作树。

```sh
mise exec -- chrono-worktree start --host-root . --config .chrono-harness/worktree.json --kind integration --name first-setup --path ../first-setup
cd ../first-setup
mise trust
mise run harness-setup
```

将生成的宿主配置提交到这棵工作树，并向默认分支提出 PR。有了后继提交之后，创建工作树会使用登记的工作流目标。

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

将答案和生成文件一并提交。干净 CI 使用相同的安装器和通道选择。`tool_versions` 的键是工具命令名，每个值都可以是 `stable`、`preview` 或精确的发行标签。`tool_install_channels` 还支持 `pinned`，用来读取仓库的固定配方。[固定配方](../.config/mise/conf.d/chrono-harness.toml)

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

每个 Rust 生产项目和脚本都必须在自己的测试计划中运行 Verus。新增或修改业务判断时，在生产函数上写明契约，并把对应的证明根和 Verus 操作登记到 FILEMAP 与 projects。每个已登记的生产证明都必须能从源码选中并在该计划中执行。缺少证明根、Verus 操作或调度时，检查会报告对应项目和缺项。

列表处理函数把已排序的记录和页长传给 `api/src/pagination.rs`。`verify.pagination` 证明函数按页长保留输入前缀，仅在前缀非空且还有记录时返回末项下标。页长为零时返回空页和空游标。讨论区话题和评论传入页长 20，从返回的下标取得记录 ID。MongoDB 查询顺序和 HTTP 响应由 API 行为测试验收。运行 `mise exec -- chrono-harness check` 检查已提交的候选。

服务账号授权复用已登记的 `verify.proxy-condition` 操作和 `api/src/permissions/decision.rs` 中的生产函数。证明覆盖个人管理员判定、候选与版本要求、更新一项账号记录。证明以站点已验证 NyxID 签名、防重放与委托查询结果、按同一动作和主体查询策略、以及以 MongoDB 版本条件写入为前提。HTTP 测试覆盖这些边界。

## 依赖更新

模板每天检查 GitHub Actions、网页 npm 包（含 Assistant SDK 标签）和 API 的 Cargo 依赖，更新目标是仓库当前的默认分支。在 GitHub 仓库设置中开启 **Allow auto-merge**，并为该分支指定实际 PR 状态检查为必需，Dependabot PR 便会在检查通过后自动合并。

在新仓运行首次 `mise run harness-setup`，提交生成的仓库和分支设置，再调整依赖更新。Copier 的 `dependabot_updates` 接受原生 v2 更新列表。每项使用 `package-ecosystem`、`directory` 或 `directories` 和 `schedule`；例如将现有 `schedule.interval` 从 `daily` 改为 `weekly`。将你要采用的完整列表写入一个 YAML 数据文件，顶层字段为 `dependabot_updates`，然后运行：

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: --answers-file .chrono-harness/template-answers.yml --data-file updates.yml
```

要保留依赖更新 PR 并手动合并，在数据文件中设置 `dependabot_auto_merge: false`。要停用定期版本更新，设置 `dependabot_updates: []`。检查并提交生成的 `.github/dependabot.yml`、`.github/workflows/dependabot-auto-merge.yml` 和模板答案的变更。GitHub 的安全更新可在仓库设置中单独管理。
