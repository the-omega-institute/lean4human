# 部署应用

[English](deployment.md) · **简体中文**

在用模板创建的仓库里，将默认配置提交到准备发布的分支。[快速开始](quickstart.zh.md)

## 发布网页和 API 镜像

在自己的仓库打开 **Actions → Publish Nyx app → Run workflow**，选择要发布的分支，填写 `project` 和 `app`。个人应用留空 `org_id`。组织应用填写 NyxID 组织 UUID，并使用拥有该组织管理员角色的 NyxID 账号。 在所选提交上，用 `git rev-parse HEAD` 的完整 SHA 填 `candidate`，用 `git merge-base HEAD origin/默认分支名` 的结果填 `base`。若结果等于 HEAD，填第一父提交 `git rev-parse HEAD^1`。没有父提交时留空 `base` 并勾选 `initial`。

打开成功运行的 **Summary**，执行第一段命令，用 NyxID CLI 登录，再用 `gh` 下载本次运行的 `app.json` 和 `images.patch.json`。也可从本次运行的 **Artifacts** 下载这两个文件。若 GHCR 包为私有包，创建应用前先让 chrono-cd 取得两个镜像的拉取权限。[CLI 安装和私有包访问](../infra/chrono-cd/README.zh.md#首次上线)

## 创建或更新应用

- **首次部署**执行 Summary 中的「首次创建」命令。它用 `PUT` 和 `If-Match:0` 提交完整的 `app.json`。规格会申请托管 MongoDB。chrono-cd 在部署第一个应用时创建项目。
- **更新已有应用**时，用相同的 `project`、`app` 和 `org_id` 运行 **Publish Nyx app**。在新一次运行的 Summary 执行镜像与副本更新命令。它用 `PATCH` 提交 `images.patch.json`，设置本次镜像、2 个网页副本和 3 个 API 副本。[更新和回退](../infra/chrono-cd/README.zh.md#更新与恢复)

## 验证线上应用

如本机已有资源清单，可在 `git rev-parse --path-format=absolute --git-common-dir` 返回的目录下查看 `lean4human/local-resources.md`。

打开创建或更新响应中的 `url`。执行 Summary 中的状态命令，确认 `phase: ready`、网页、API 的就绪副本分别为 2 和 3，并且 `route.serving: true`。用 `images.patch.json` 核对 `pods[].app_container.image_id` 中的运行镜像摘要。访问同一域名的 `/api/app`，核对发布的 `name`、`layout` 和 `theme`。

## 合并后自动部署

首次部署完成后，设置 `CD_PROJECT`、`CD_APP`，组织应用再设置 `CD_ORG`，与已有部署目标保持一致。在 GitHub 的 `production` 环境设置 `CHRONO_CD_API_KEY`。默认分支的发布输入有改动时，Actions 会发布并验证两个镜像。通过 **Deployments → production → View deployment** 打开站点，或在该次运行的 **Summary** 查看已验证的网站 URL、generation 和 revision。[分支规则和部署凭据配置](../infra/chrono-cd/README.zh.md#启用自动部署)

## 在 chrono-cd 中定位一次请求

网关将 `/api` 交给 summer-rs 服务，网页请求交给 Nginx。两个服务都在响应头返回 `x-request-id`，并向标准输出写入一行 JSON 格式的 `http_request` 事件。chrono-cd 可以读取当前容器输出，也可以从 VictoriaLogs 检索历史事件。定位时使用服务名和请求标识。

| 服务 | JSON 解码后的字段 | 路由和耗时 |
| --- | --- | --- |
| API | `fields.event`、`fields.request_id`、`fields.method`、`fields.route`、`fields.status`、`fields.duration_ms` | 路由模板，耗时单位为毫秒 |
| 网页 | `event`、`request_id`、`method`、`route`、`status`、`duration_s` | 路由类别，耗时单位为秒 |

登录 NyxID，按发布时的配置设置 `CD_PROJECT`、`CD_APP`，组织部署还要设置 `CD_ORG`。将 `APP_URL` 设为已验证的网站源地址。从部署状态读取服务名。

```sh
base="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
scope=${CD_ORG:+org_id=$CD_ORG}
nyxid proxy request chrono-cd "$base/status?${scope}" --output json |
  jq '{phase, services: (.services | keys)}'
```

将 `service` 设为 API 服务名。发起一次 GET 请求，记录响应标识，然后在当前各副本中查找这一条日志。网页探针保持静默，成功的 API 探针只在 DEBUG 级别写入。

```sh
request_id=$(curl -fsS -D - -o /dev/null "$APP_URL/api/app" |
  awk 'tolower($1) == "x-request-id:" {gsub(/\r/, "", $2); print $2}')
printf '%s\n' "$request_id"
nyxid proxy request chrono-cd "$base/logs?service=$service&tail=200&$scope" --output json |
  jq --arg id "$request_id" '.pods[].logs | split("\n")[] | fromjson? |
    (.fields // .) | select(.event == "http_request" and .request_id == $id)'
```

查询历史时，chrono-cd 返回的 `_msg` 保存一行 JSON。下面的查询将它解码，只返回时间与匹配的请求字段。

```sh
prefix=fields.
query=$(jq -nr --arg p "$prefix" --arg id "$request_id" '
  "* | unpack_json | filter \($p)event:=\"http_request\" AND \($p)request_id:=\($id | tojson) | fields _time, \($p)request_id, \($p)method, \($p)route, \($p)status" | @uri')
nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&query=$query&limit=10&$scope" --output json |
  jq '{start,end,count,truncated,lines}'
```

定位网页请求时，打开页面，从响应头复制 `x-request-id`。将 `request_id` 设为该值，`service` 设为网页服务名，`prefix=''`，再生成查询。核对响应状态和路由类别。页面请求与页面发起的 API 请求各有各的标识。

历史日志保留 90 天。默认查询最近 1 小时，可传 RFC 3339 UTC 时间 `start` 和 `end`，单次跨度最多 31 天，最多返回 10,000 行。`truncated` 为真时缩短窗口。`errors` 和 `warnings` 预设按关键词查找，定位 HTTP 失败可按结构化状态码筛选。

容器重启后，选择 `app_restarts` 大于零的 Pod，将 `pod` 设为它的名称，读取它上一次运行的日志。Pod 已替换时，在历史查询中指定事故时间窗口。

```sh
nyxid proxy request chrono-cd "$base/status?$scope" --output json |
  jq --arg s "$service" '.services[$s].pods[] | select(.app_restarts > 0) | .name'
nyxid proxy request chrono-cd "$base/logs?service=$service&pod=$pod&previous=true&tail=200&$scope" --output json
```

## 按时间窗比较耗时

复用上文的 `base` 和 `scope`。把 `start`、`end` 设为 RFC 3339 UTC 时间，例如 `2026-12-08T17:00:00Z` 和 `2026-12-08T19:00:00Z`。将 `web_service`、`api_service` 设为部署状态列出的服务名。三次查询分别在服务器上汇总该服务所有副本在窗口内完成的操作。

```sh
summary() {
  service=$1 event_field=$2 event_name=$3 groups=$4 duration=$5
  query=$(jq -nr --arg e "$event_field" --arg n "$event_name" --arg g "$groups" --arg d "$duration" '
    "* | unpack_json | filter \($e):=\($n | tojson) | stats by (\($g)) count() as samples, sum(\($d)) as total, avg(\($d)) as mean, quantile(0.95, \($d)) as p95, max(\($d)) as maximum | sort by (total desc)" | @uri')
  nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&start=$start&end=$end&query=$query&limit=1000&$scope" --output json |
    jq -e 'if .lines == null then error(.message // "missing lines") else {start,end,truncated,groups:.count,lines} end'
}
summary "$web_service" event http_request 'method,route,status' duration_s
summary "$api_service" fields.event http_request 'fields.method,fields.route,fields.status' fields.duration_ms
summary "$api_service" fields.event operation_timing 'fields.operation,fields.outcome' fields.duration_ms
```

每一行的 `samples` 是该组的完成次数，`total` 是各次耗时之和。结果按累计耗时排序，同时给出均值、P95 和最大值。网页从 Nginx 收到首批请求字节计到请求结束，单位为秒。API 从进入中间件计到处理器返回响应，单位为毫秒。内部操作也用毫秒，并保留小数。网页和 API 分别接收网关分流后的请求。

| 内部操作 | 一个样本的范围 |
| --- | --- |
| `dispatch.owner_lookup` | 一次 MongoDB 派单宿主查找，包括竞争后重读 |
| `dispatch.local`、`dispatch.remote` | 一次本地或远程派单调用，远程调用含建立连接和等待宿主响应 |
| `github_*_headers` | 一次建仓或核验所用 GitHub 客户端调用，从发送到收到响应头或传输失败，响应正文在此后读取 |
| `snapshot_contributors`、`snapshot_taxonomy`、`snapshot_hot_problems` | 一次实际启动的快照读取，按成功或失败区分；同一窗口跳过的刷新不产生样本 |

比较优化前后时选等长窗口、相同分组和相近流量，同时查看样本数。低频组的 P95 可能由单次请求决定。派单等待已包含在相应 HTTP 请求内，累计耗时也可能来自并发执行。跨版本滚动期间一个窗口可能包含多个版本。响应里的 `groups` 是返回的分组行数；`truncated` 为真时加上操作或路由过滤再查。窗口里没有完成记录时没有可解释的分位数。
