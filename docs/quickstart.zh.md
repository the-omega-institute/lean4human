# 快速开始

[English](quickstart.md) · **简体中文**

## 运行 Lean4Human

1. 克隆 Lean4Human 或你的 fork。
2. 按本地启动说明准备工具并启动本机 Docker。在仓库根目录运行已登记的开发命令。[本地启动与数据库选项](../README.zh.md#本地启动)

   ```sh
   mise trust
   mise run app-dev
   ```

3. 打开 <http://localhost:5173/zh/> 浏览题库。通过同源的 <http://localhost:5173/api/app> 核对仓库默认配置。初始的 `name`、`layout`、`theme` 分别是 `Lean4Human`、`workspace`、`nyx`。

## 设置站点配色

修改 `app.config.json` 并重启 API。重新打开题库，通过 `/api/app` 核对配置。

## 验证并停止本地应用

在仓库根目录运行 `mise run app-dev check`。两个本地账号应各自在副本 A 发起授权、B 完成回调、C 读回会话。退出其中一个账号后，另一个仍能读取自己的数据。并发读取配置时，`requests` 和 `success` 应同为 120，`p95_ms` 应小于 1000。核对副本 B 停机前、停机期间和恢复后的 HTTP 与 WebSocket 结果。

用 `mise run app-dev down` 停止本项目的容器。数据和密钥保留，下次启动可继续使用。以上步骤无需发布权限。

接入助手前核对[当前 SDK 与工具权限](identity.zh.md)。改动持久化时先看[事件库和恢复示例](architecture.zh.md)。向主站交付时按[部署指南](deployment.zh.md#合并后自动部署)验证集成分支，再向 `dev` 提交 PR。合入后在预发布站核对配置。

## 使用编程 Agent

在仓库根目录运行 `mise run harness-setup` 绑定工具。需要额外开发指南时，按[上游安装说明](https://github.com/ChronoAIProject/chrono-app-template/blob/ff8e36b553d778c9b453ae45900893afcb10f306/docs/quickstart.zh.md#使用-ai-agent-开发)选择 OpenChrono 插件。只有工作流调用 `openchrono` 时才需[另装 CLI](https://github.com/ChronoAIProject/OpenChrono/blob/06d2d91a342a1421549fe01bf308ee3a5a49ea5a/README.zh.md#安装插件与已发布-cli)，用 `mise exec -- openchrono --version` 确认。安装插件不会改变[本站 CI 检查](../.chrono-harness/projects.json)。开发时遵守[本仓指南](../CLAUDE.md)和[应用框架技能](../.agents/skills/app-frameworks/SKILL.md)。
