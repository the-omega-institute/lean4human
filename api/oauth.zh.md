# 让访客使用 NyxID 登录

[English](oauth.md) · **简体中文**

示例站的 **Account → Sign in with NyxID** 使用 OpenID Connect 授权码流程。登录成功后，页面显示 NyxID 确认的用户身份。部署自己的应用时，使用自己的 OAuth 客户端；Agent 经代理调用 API 的连接另按[服务注册指南](README.zh.md)登记。

## 注册 OAuth 客户端

将 `APP_URL` 设为 chrono-cd 返回的 HTTPS 站点根地址，末尾去掉斜杠。组织应用在下面的注册命令加入 `--org <自己的组织 UUID>`。已登录 NyxID 的终端可以使用以下命令。请在同一个 Bash 会话中执行本页命令，以便临时目录及变量继续有效。

```bash
set +x
umask 077
oauth_dir=$(mktemp -d)
nyxid developer-app create --name 'My Nyx app' --client-type confidential \
  --redirect-uri "$APP_URL/api/auth/nyxid/callback" --allowed-scopes 'openid profile' \
  --delegation-scopes '' --broker-capability false --terminal --output json > "$oauth_dir/client.json"
```

`id` 是公开的客户端 ID，`client_secret` 只交给 API。官方 NyxID 提供 S256 PKCE、RS256 签名和 `client_secret_post`。自托管 NyxID 可通过 API 环境变量 `NYXID_OAUTH_DISCOVERY_URL` 指向其 HTTPS OIDC 发现文档。

## 配置 chrono-cd

设好自己的 `CD_PROJECT`、`CD_APP`、`API_SERVICE`（创建工件中路由为 `/api` 的服务名），组织应用再设置 `CD_ORG`。在 API 服务存入两项密钥，然后将公开配置和密钥名称加入规格。下例读取当前 generation 和完整密钥名称，保留已有配置。

```bash
(
  set -euo pipefail
  app_path="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
  scope=""
  if [[ -n "${CD_ORG:-}" ]]; then scope="?org_id=$CD_ORG"; fi
  openssl rand -base64 32 > "$oauth_dir/cookie-key"
  jq --rawfile key "$oauth_dir/cookie-key" \
    '{NYXID_OAUTH_CLIENT_SECRET:.client_secret,NYXID_OAUTH_ENCRYPTION_KEY:($key|rtrimstr("\n"))}' \
    "$oauth_dir/client.json" |
    nyxid proxy request chrono-cd "$app_path/services/$API_SERVICE/secrets$scope" \
      --method PUT --data - --output json
  nyxid proxy request chrono-cd "$app_path$scope" --output json > "$oauth_dir/app.json"
  jq --arg svc "$API_SERVICE" --arg origin "$APP_URL" --slurpfile client "$oauth_dir/client.json" \
    '{services:{($svc):{env:{PUBLIC_BASE_URL:$origin,NYXID_OAUTH_CLIENT_ID:$client[0].id},
      secret_keys:(((.spec.services[$svc].secret_keys // []) +
        ["NYXID_OAUTH_CLIENT_SECRET","NYXID_OAUTH_ENCRYPTION_KEY"]) | unique)}}}' "$oauth_dir/app.json" |
    nyxid proxy request chrono-cd "$app_path$scope" --method PATCH \
      --header "If-Match:$(jq -r .generation "$oauth_dir/app.json")" --data - --output json
)
```

将需要留存的密钥移入自己的密钥管理器，然后删除本次临时文件。更换 Cookie 密钥会使既有网页会话失效。若仓库已启用自动部署，按[更新部署 Key 权限](../infra/chrono-cd/credentials.zh.md)从新规格刷新受限权限。

打开 `/zh/account` 完成登录，账户页会显示已核验的账号。本地开发可以使用 `PUBLIC_BASE_URL=http://localhost:5173`，并在测试客户端登记完全相同的回调地址。

## 浏览器会话有效期

如果换发成功后身份查询暂时不可用，API 加密暂存新凭据，返回 503。下次请求只重试身份查询。核对成功前暂停认证，暂存凭据到期后需要重新登录。若换发请求本身的结果无法确认，本站终止此次登录，避免重复使用同一刷新令牌。

保密客户端保留 `openid profile`。NyxID `8248bf96` 的[普通授权码交换与刷新](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L3053-L3111)都会返回刷新令牌，均不要求 `offline_access`。[Broker 分支](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L2892-L2929)会先检查该权限再决定是否向调用方返回刷新令牌。下文的 GitHub 授权有独立的权限要求。

| 凭据 | 固定版 NyxID 源码中的有效期 | 本站 API 的用法 |
| --- | --- | --- |
| [ID 令牌](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/crypto/jwt.rs#L1258-L1286) | 3600 秒 | 登录时验证，到期时间限制首段有效期。 |
| [访问令牌](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/config.rs#L1478-L1483) | `JWT_ACCESS_TTL_SECS` 默认 900 秒 | 以实际返回的 `expires_in` 为准，每段最长一小时。 |
| [刷新令牌](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/services/token_service.rs#L1138-L1159) | `JWT_REFRESH_TTL_SECS` 默认从每次签发起 604800 秒（七天） | 长期未访问可能在 30 天内就需要重新登录。部署时可调整这两项默认值。 |

回调时，API 将凭据加密存入 MongoDB 的 `discussionOAuthGrants` 集合。加密的 HttpOnly Cookie 保存已核验的个人资料，入库成功时还包含指向授权记录的随机标识。OAuth 令牌只留在服务端。仅在收到非空刷新令牌且确认写入成功后，才签发**登录满 30 天**到期的 Cookie。否则沿用短登录，至 ID 令牌到期或登录满一小时，以较早者为准。短登录下的授权也受访问令牌有效期限制。

对于可续期会话，API 使用前先核对对应记录和截止时间。ID 令牌到期、访问令牌到期、登录满一小时，三者中最早的时刻结束首段有效期。此后首个需要该会话的请求才会触发换发。无人访问时不发请求。

```text
API 副本 -> MongoDB    同一会话的同一版凭据只领取一次
         -> NyxID      POST /oauth/token 提交 grant_type=refresh_token、
                       refresh_token、client_id 和 client_secret
         -> NyxID      GET /oauth/userinfo 使用新的 Bearer 访问令牌
            | sub 相同 -> 在 MongoDB 中替换已领取的凭据
            |             -> 沿用原会话，保持原 30 天截止时间
            | sub 缺失或不符 -> 拒绝访问
```

NyxID 换发时不返回新 ID 令牌。API 将 [UserInfo](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L3422-L3449) 返回的 `sub` 与登录时验证的主体比较。写回成功后，新访问令牌到期、换发满一小时或原登录满 30 天，任一条件满足即结束本段有效期。换发结果不确定时不重放。记录丢失或无法确认换发成功时不得认证。MongoDB 通过 TTL 索引另行清理过期记录。

选择**退出登录**会删除本站授权并清除 Cookie，在途换发不能重建已删除的记录。删除失败时返回 503，待 MongoDB 恢复后可重试。上游 [`POST /oauth/revoke`](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L4096-L4134) 可撤销本客户端的当前刷新令牌，本站在[下一次换发](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L7757-L7770)收到 `invalid_grant` 时识别撤销。该撤销接口对未知令牌也会返回 200，普通访问令牌 JWT 不会因此立即失效。

## 使用组织讨论区

打开**讨论区**并选择自己所属的组织。API 向 `/oauth/userinfo` 核对访问令牌的主体，再向 NyxID 读取当前组织列表或角色。若短登录缺少可用的授权，请重新登录以打开组织讨论区。NyxID 无法核验角色时，依赖该角色的操作暂停。[讨论区权限](README.zh.md#讨论空间)

你在账户页点击「添加到我的 NyxID」时，主站通过 [NyxID 管理库](src/auth/service_setup.rs) 读取你的个人连接。已有连接会打开配置或管理页。没有个人连接时，主站先核实[目录条目](README.zh.md#为个人用户开放添加入口)指向当前部署，再申请托管确认链接。连接清单不完整或来源不明时，主站停止开通。

读取连接可能触发开通。主站对每次操作只发送一次连接查询、至多一次目录查询和一次链接申请。每个请求含响应读取最多 8 秒，成功响应最多 20 MiB。若确认链接的响应丢失，主站不会自动重发申请。请先在 NyxID 核对现有连接。

## 绑定 ORCID

登录后在账号页选择绑定 ORCID。本站只请求 `/authenticate`，按 [ORCID 授权码流程](https://info.orcid.org/documentation/integration-guide/getting-started-with-your-orcid-integration/)确认 iD。每个账号与 iD 只能绑定一次，奖励默认 100 分 Paper 积分。管理员可在管理页的 Paper 设置中保存非负整数。0 表示可以绑定但不赠分。当前不提供换绑。署名与此绑定互相独立。

在 API 服务的密钥存储中配置 `ORCID_CLIENT_ID` 与 `ORCID_CLIENT_SECRET`。同一个客户端需登记两个精确的回调地址。

- 主站使用 `https://lean4human.org/api/auth/orcid/callback`
- 预发布使用 `https://just-for-staging.lean4human.org/api/auth/orcid/callback`

同源表单向 `POST /api/auth/orcid/start?locale=zh` 提交当前 subject。服务器用 PUBLIC_BASE_URL 生成回调。MongoDB 的 orcidOAuthStates 存储一次性状态摘要，限发起登录会话在 10 分钟内使用。仅服务端换码，收到的令牌不会保存。账号页根据本人 `GET /api/v1/account/orcid` 的 orcid 和 enabled 显示绑定和授权可用性。

orcidBindings 按 Paper 账号键和规范 iD 分别保证唯一。该记录同时是奖励凭据。首次绑定时保存当次读取的奖励，之后改配置不会改变已发奖励。早期没有 reward 字段的记录按 100 分计一次。回调中断后先刷新账号页，尚未绑定再重新授权。停用客户端可暂停新绑定，保留原记录与积分。恢复数据时一并恢复该集合，不要重发积分。

## 解答论文链接

GitHub 向原站发送题仓工作流的签名通知。原站核对运行记录、含稿提交、已接收的解答、标签和 Release 元数据，把版本和三个文件的摘要写入 MongoDB。更新链接时不取文件内容。

- 题页匿名调用 `GET /api/v1/problems/{problemId}/solution-paper?linksOnly=true&view=public`，只读 MongoDB。返回下列文件信息。核实本版归档后可另有 `doi`、`conceptDoi` 和 `recordOrigin`。同版公开书目匹配时，`bibliography` 提供 `title`、`publishedOn`、`version` 和按原序排列的 `authors`。每位作者有 `name` 和 `kind`（`personal` 或 `organization`），有据时附 `affiliation` 和 `orcid`。没有书目仍可读已核验文件。
- `GET /api/v1/problems` 中的 `solutionPaper` 摘要表示有同版解答论文，可同时含本版 `doi` 与 `recordOrigin`。列表和题页均使用同站、同版本归档回执。生产与预发布共用读取逻辑，测试 DOI 标明 Zenodo Sandbox，直达相应记录。用 `solutionPaper=available` 或 `solutionPaper=doi` 筛选，默认涵盖全部状态，显式条件仍生效。DOI 筛选遇到归档查询故障返回 503。
- 同一单题接口的 `linksOnly=true` 单独使用时仅返回文件信息。`view=public` 在新版优先，旧服务忽略 `view` 时仍只查本地。响应包含 `repository`、`commit`、`tag`、`targetDigest`、`manifestSha256`、`pdfSha256`、`sourceSha256`、`pdfUrl` 和 `sourceUrl`。两个地址直达同一 GitHub Release 的 PDF 和 ZIP。缺少匹配版本时返回 404。
- 省略 `view` 和 `linksOnly` 时，接口还会查询已核验的 DOI。[归档技能](https://github.com/the-omega-institute/lean4human-agent-skills/blob/b65b680e67c51164f7fccdbcc3d558b180591645/skills/lean4human-paper-archive/SKILL.md)直接从 GitHub 核对清单、原件和合入稿。本站不提供解答论文的 PDF 或 ZIP 下载路由。

如需刷新单题，当前组织管理员使用本人的 NyxID 连接，携带签名代理断言和 `account:read` 委托。向 `POST /api/v1/admin/problems/{problemId}/solution-paper/refresh` 发送 JSON，顶层仅传必需的 [agentDisclosure](../docs/PRD-agent-disclosure.zh.md)。服务端自行确定题仓和版本。保存成功后返回 200 和链接元数据。题目变更或已有更新版本时可能返回 409，先回读当前版本再决定是否重试。上游服务不可用时返回 503。刷新不触发投稿，也不批量更新其他题。

签名回调处理公开稿件时，先按清单核实 PDF 和 ZIP。接收端边读边算 SHA-256 和 MD5，用匿名临时文件检查页树和源码，再向本站绑定的 chrono-cdn 以只创建方式写入 `solution-papers/<sha256>.pdf` 和 `.zip`。冷启动时重新核对 GitHub 版本与清单，命中对象则回读并核验，内容冲突时停止。两份原件核验成功后记录 `solution_files_ready`，该事件不代表已取得 DOI。

首次归档和修订均先复核授权，再匿名读取同站 CDN 的 `paper.pdf`（`archive_source`），以定长请求传至 Zenodo（`archive_upload`）。每次最多读取 8 KiB，在发出最后一块前核对长度、文件结尾和 SHA-256。发布前回读草稿，确认只有这一份完整文件，并比对获批 PDF 的原件。GitHub Release 的清单和源码包仍用于本版审核与恢复。

## 平台向 Zenodo 直发联署稿

本人直接调用科研技能并要求执行时，即授权本次任务内的操作。选择仅用 GitHub 时，技能核实投稿身份、原站、原题仓和固定目标，沿用已有的限制和撤回，不读取或设置站内持续授权。公开前逐版核实贡献和各方权利。缺少逐版审核能力时不添加归档声明。

在原题仓提交含证明与 `paper/note.tex` 的 GitHub PR。选题技能可选。补稿沿用原仓权限。只交文件时，发出 PR 就可离开。纯 GitHub 归档还需在同一个 PR 留下本版明确委托，无需注册本站、调用 NyxID、登录 Zenodo 或等待回调。

联署稿在 TeX 末行写一行 `% Lean4Human-Zenodo-v1 ` 和一个 JSON 对象。字段为 `title`、`abstract`、按序的个人 `authors`、`project_contribution` 和 `ai_use`。分段姓名沿用 `given` 和 `family`。每人写 `contribution`，可选填本人的 `orcid` 和 `affiliation`。姓名和 iD 为自报信息。这条声明提出[联署归档申请](../docs/solution-paper-authorship.zh.md)。个人稿和只交文件的稿件省略声明。

**保留完整署名。** 同一站点的 `/api/openapi.json` 和 `/api/nyxid/openapi.json` 顶层以 `"x-lean4human-zenodo-unsegmented-name": true` 声明此能力。经作者确认的单名、登录名、笔名或不可拆分的完整姓名（包括空格和原语序）原样放进 `family`，省略 `given`。例如 `{"family":"星河","contribution":"证明"}`。账号送审按相同次序传 `work.authors[i].name` 和对应的 `work.creators[i].person_or_org`，例如 `{"type":"personal","family_name":"星河"}`，省略 `given_name`。省略处不能传空串或 null。两种表示可以同稿使用。未声明能力时仍可提交已确认的分段姓名。缺少无损表示时保留归档待办，说明缺口，只在已有授权允许时先交文件。不得猜拆、重复填名或改成机构。格式支持不替代定稿同意、权利核验和逐版审核。

账号归档时，只有核实每位作者的授权覆盖本版和相应用途后，才可将 `work.authorship.authors_approved` 设为真。已明确委托自动发表且渠道允许时，无需作者逐版读稿。不得据此声称作者已亲自审阅。平台仍逐版审核。

**GitHub 委托。** 原 PR 投稿人核实各作者的授权覆盖本版定稿、结论、署名、公开字段、CC BY 4.0 和归档后，在原 PR 单独评论一行 `/lean4human authorize-doi <PR head SHA> <私存依据 SHA-256>`。技能可用原投稿人身份在已授权范围内完成这一步，无需本人再操作。使用小写十六进制，可附标准工作事件。改稿后重新核对依据。保留原评论，编辑过的授权无效，互相矛盾的摘要会暂停归档。核对时读取原 PR 评论，最多十页各 100 条，超出范围时暂停。本人可在原 PR 单独评论 `/lean4human withdraw-doi`。平台在读取审核详情、审批与每次外发前核对原渠道，观测到撤回即持久停止，公开题页显示本版状态。已交给外部的操作只核对，已发表的工作通过题页联系入口处理更正。请勿在题仓或 DOI 元数据放入私人证件、签字或授权原文。

**账号委托。** 首解账号待 Release 就绪，按顺序提交 `POST /api/v1/account/zenodo-editions` 与 `POST /api/v1/account/zenodo-submissions`。前一项含 `work`、`evidence` 和持续授权版本 `consentRevision`，返回 `edition`。独立单篇授权用 `singleEdition:true`，不与持续版本并用，不可由持续授权失败自动改来。后一项传入最多 100 项 `editions`，返回 `batch`。通过同路径 GET 查看状态，`zenodo-editions/withdraw` 用原 edition 撤回，仍保留公开历史。任何旧客户端都必须经过逐版审核。

**先核对原连接。** 批次查询 GET 可用个人签名身份读取。登记、撤回、提交和恢复批次的四个 POST 还要求同一主体的一种有效凭据。个人自定义连接使用 `account:read` 委托。已登记的服务也可以在没有委托时转发本人的访问令牌。只有签名身份的目录连接可以读取批次，但不能提交。不要为此切换连接或扩大权限。

首次登记收到 403 时停止登记，保留响应的 `error`、`requestId`、站点和时间。请求号与响应头 `x-request-id` 一致。代理命令行只显示错误正文时，可从 `body.requestId` 取得。需要协助时通过私下渠道提交这些信息。管理员可按请求号查找 `zenodo_edition_denied`。不要公开原稿、凭证或授权材料，不自动更改授权或重发。

| 首次登记返回的错误 | 本人核对项 |
| --- | --- |
| `zenodo_participant_required` | 用原站同一个人连接核对 `GET /api/v1/me` 及委托。 |
| `zenodo_evidence_required` | `evidence` 应为私存依据的 SHA-256，64 位小写十六进制。 |
| `zenodo_publication_permission_required` | 核实本版公开发表的实际授权和 `work.authorize_publication`。 |
| `zenodo_deposit_permission_required` | 核实本版 Zenodo 归档的实际授权和 `work.authorize_zenodo`。 |
| `zenodo_byline_required` | 核对下方署名条件。 |
| `zenodo_mandate_required` | 复核所选委托及其当前版本。不得自动切换到单篇授权。 |

联署的 `work.authorship.track` 为 `joint`。个人署名非空且不可冒用平台、项目或公司名称。`work.authors` 的最后一项严格为 `{"name":"The Omega Institute","affiliation":"A project of ChronoAI Pte. Ltd., Singapore"}`。`authorship.contributions` 与所有作者一一对应，含项目方，每项非空。`corresponding_author` 为从 0 开始的个人作者下标。`ai_use` 需填写实际使用情况。

**审核。** 管理员从论文工作台进入。个人签名 Agent 和网页使用同一位当前管理员的身份。每次请求都核实个人身份与组织角色。签名请求需要原站 NyxID 连接及 `account:read` 委托，`paper.publication-review` 默认允许 `admin`。组织权限中显式设置 `agentRoles:[]` 禁用 Agent，`agentRoles:null` 恢复默认，省略则保持原值。已配置的签名条件仍须满足。组织 Key 和服务账号不能审核。GET `/api/v1/admin/publication-reviews` 读取持久待办，`/{id}` 获取详情，`/{id}/pdf` 和 `/{id}/tex` 读取已核对的原件。POST 详情路径使用 `revision`、UUIDv4 `requestId`、`action`。领取 `claim` 有效 30 分钟，`release` 释放。补证、退修、拒绝、撤销分别为 `hold`、`return`、`reject`、`cancel`，需填理由。退修可附同题仓 PR。通过 `approve` 要求已逐项验证原件和权利，传入 `rightsVerified:true`、详情中的 `expectedRightsDigest`（即已核对的 evidence 值）和具体核查记录 `evidence`。摘要仅供比对，不能替代真实同意。409 时回读原请求回执和当前版本。Agent 写操作附实际分工披露。修订通过原题仓的只改论文 PR 进行，重新构建并重审，保留原首解与积分。

`executionStatus` 为 `blocked`、`duplicate`、`uncertain` 或 `checking` 且批准仍有效或结果未决时，可按当前版本发送 `resume` 核对原请求。`reconciling` 期间等本次处理结束。未能核实已发出的发布请求时保留未决状态，不能重新发号。

原站收到 GitHub 签名的构建完成事件后，独立的投稿流程核对已接收的证明、合入 PR 和题仓 Release，按根仓与含稿提交持久化一次操作。分别记录 PR 提交人、论文作者和上传人。上传人是平台机密应用的所有者。后端用 `client_credentials` 申请 `deposit:write deposit:actions`。客户端凭据只存入 API 服务密钥，不回退个人令牌。

两站用相同的 `ZENODO_BASE_URL`、`ZENODO_CLIENT_ID` 和 `ZENODO_CLIENT_SECRET`。预发布配 `https://sandbox.zenodo.org` 及该应用的凭据，正式站配 `https://zenodo.org` 及其凭据。缺少配置时关闭直发。授权、上传、发布与记录读取始终使用同一地址。仅下载文件时，按 Zenodo 返回的 302 到其 CERN 网关匿名读取一次。不得转发平台凭据或记录临时链接。下载结果与原发布文件逐字节核对。沙箱记录仅供测试。

各 API 副本在 MongoDB 的 `zenodoClientGrants` 中共享加密令牌，按服务地址和应用区分。只有抢到同一代记录的副本才能换发。请勿在本地用线上应用申请令牌，这会使集群正在使用的令牌失效。授权端明确返回 HTTP 400 或 401 且错误为 `invalid_client` 时，修正应用配置后的下一次投稿或原通知重送可重新申请。归档接口返回 401 时，仅使匹配的令牌失效，原批次最多立即再执行一次，仍须核对原账本和上传人。403、换发结果未知或上传人改变时停止。

已核验的联署稿若因平台授权不可用而未建批次，后台启动后立即检查，以后每分钟检查一次。定时检查与普通收件并行，定时器可认领时记录 `zenodo_retry_ready`。收件箱查询索引单独准备，结果见 `zenodo_retry_index`。单次认领的数据库执行时间上限为 3 秒。即使查询索引不可用，创建批次前仍必须准备版本和批次唯一索引。每个副本一次最多认领一篇。首次等待 1 分钟，之后依次等待 5 分钟、15 分钟、每次 1 小时，最多自动重试 12 次。进程中断后，其他副本可在 5 分钟后接手。每次都复核原站点、目标服务、签名通知对应的运行、提交、文件清单和稿内声明。定时器不能解锁未确认的授权，也不能重发状态未知的发布请求。旧版没有保存失败代码，仅为 [#2116](https://github.com/the-omega-institute/lean4human/issues/2116) 已核实的 9220 原版补齐条件。

按 `release` 关联 `zenodo_release_intake_failed`、`zenodo_retry_claimed` 和 `zenodo_release_intake`。失败记录给出错误码、已试次数和下次等待秒数，0 表示停止。每个副本启动时记录 `zenodo_retry_worker_started` 和启用状态。旧收件未命中时看 `zenodo_retry_skipped` 的原因，反映判定后回读的当前状态，可能已有另一副本完成。过期结果的原因为 `superseded`。收稿成功后按 `batch` 找 `zenodo_publication_result`，仅在 `verified` 时核对 DOI 和公开文件。日志不含授权正文、令牌和临时链接。

排查时先找 `zenodo_grant_blocked`。若 `request_sent=false`，该次在本站停止。对外调用看 `zenodo_http` 的阶段、响应头耗时（毫秒）和实际 HTTP 状态。403 表示请求被拒，429 表示限流，5xx 表示上游或网关返回错误。连接失败和超时没有 HTTP 状态，单靠这些现象无法定位故障方。200 后出现 `zenodo_oauth_invalid_response` 表示读取或核验授权响应失败。HTTP 成功也要以最终文件核验结果为准。

迁移旧版首次授权时，先确认旧副本全部退出。重送原 GitHub 签名通知后，若日志出现 `zenodo_legacy_grant_observed` 且收稿失败，确认尚无批次并且已超过原请求的 8 秒时限，再重送同一通知。服务端会复核站点、稿件、运行与尝试编号及同一代未绑定的旧记录。新请求不按时间自动解锁。无需管理员提交令牌。

原站核实公开记录的父号、版次、作者、许可和文件清单后，默认的论文元数据响应可返回 `recordOrigin`、`doi` 与 `conceptDoi`。新发布的公开文件只有 `paper.pdf`。已发表的历史双文件记录仍按 `paper.pdf` 和 `source.zip` 核实。修订从上一版建立新版本，沿用同一概念 DOI。

新版上传账本用 v2 记录单 PDF 方案，沿用原有的稿件版本和操作标识。旧账本中的未完操作只有在能确认旧文件初始化尚未发送时，才可切换方案。其他未完操作保留原句柄，等待核对。已发出但结果不明的发布请求只回读原记录，按发出请求时的账本核对文件。写入超时或收到 504 时保留原账本和已确认的对象，回退也要保留。重送沿用原操作，禁止重放结果不明的写入。

## 绑定 GitHub 账户

将 GitHub App 的回调配置为 `PUBLIC_BASE_URL/api/auth/github/callback`，与 NyxID 登录使用相同来源。在 API 服务上设置 `GITHUB_APP_CLIENT_ID`，从部署密钥存储注入 `GITHUB_APP_CLIENT_SECRET`。API 通过 [GitHub App 用户授权](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app) 取得令牌，并用 `GET /user` 核对账户。

登录 NyxID，在**账户**页点击**绑定 GitHub 并授权代查**，在同一浏览器完成 GitHub 授权。你主动发布题目、审核来源或复核证明时，本站可以使用你的个人额度读取公开仓库。若原绑定缺少凭据或授权已过期，请直接重新绑定同一 GitHub 账户，原署名不变。只有切换到其他 GitHub 账户才需先解绑。旧 NyxID 会话缺少已核验的签发方时需要重新登录。

- `POST /api/auth/github/start?lang=zh&delegate=true&renew=true` 返回 `{authorizeUrl}`，申请 `offline_access`。两项授权参数必须同时为真，否则返回 400。回调核对同一有效会话，原子消费十分钟有效的 state，并用 S256 PKCE 交换授权码。成功标记为 `github=linked`。
- `GET /api/auth/github/identity` 返回 `enabled`、`identity`（`{githubId, login}` 或 `null`）、`delegation`、`renewRequested`、`accessExpiresAt` 和 `refreshExpiresAt`。时间为 Unix 秒或 `null`。代查状态为 `none`、`temporary`、`renewable`、`expired` 或 `unavailable`。若已请求续期但 GitHub 未签发可用的刷新凭据，返回 `temporary` 和 `renewRequested=true`。读取状态不会续期。
- `DELETE /api/auth/github/delegation` 停止代查并保留绑定。解除绑定使用 `DELETE /api/auth/github/identity`。两者成功都返回 204。写操作要求来源与站点匹配。[账户页](../web/src/GitHubAccount.tsx) · [HTTP 参考](src/github.rs)

MongoDB 的 `githubIdentities` 为已核验的 NyxID 身份 `(issuer, subject)` 和 GitHub 数字账号 ID 的十进制字符串 `githubId` 分别建立唯一索引。证明贡献按当前绑定归属，`login` 仅用于展示。`readGrant` 指向 `githubOAuthStates` 中加密的访问和刷新凭据。密钥由 OAuth 客户端密钥独立派生，密文绑定部署、客户端、双方身份和到期时间。访问凭据最长有效 8 小时，刷新凭据最长有效 6 个月，均以 GitHub 给出的更短期限为准。访问凭据到期后的首次合规读取才尝试续期。各副本对同一版本至多换发一次，结果不确定时不重放。TTL 索引清理过期记录。

`/api/github/webhook` 收到 App 签名的 `github_app_authorization` 撤权通知后暂停该用户的代查，保留署名关系。通知可能晚于重新授权，因此下一次符合条件的请求先由[应用核验当前令牌](https://docs.github.com/en/rest/apps/oauth-applications#check-a-token)。HTTP 200 且授权和暂停标记均未改变时才恢复代查。HTTP 404 会清除该授权。其他结果继续暂停代查。
