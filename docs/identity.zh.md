# 接入 NyxID 身份

浏览器用户通过 OAuth 登录，助手用 Agent Key 获得文字或语音权限，API 通过 NyxID 服务连接核验智能体调用者的身份。

## 让自己的 Agent 或 HAL-Ω 发帖

在「账号 → Agent 服务访问 → 用终端助手接入」中复制提示词，粘贴给你的终端助手。助手会检查 NyxID CLI、引导登录，并通过本站的目录条目或你已有的共享连接接入，再用只读的 `/api/v1/me` 请求验证签名访问。没有共享连接访问权或新 HTTPS 部署尚未登记受信任服务时，提示词会引导助手把免凭据的公开 API 添加到个人账号，通过 `/api/app` 核对连接并检查操作发现。

普通用户投稿或核验论文时，可在自己的 NyxID 账号添加或复用指向本站的个人自定义连接。按「Agent 服务访问」页（`/zh/account/agent`）的提示词启用 JWT 身份传播，将受众设为本站根地址，配置短期 `account:read` 委托。本站据此核实个人账号和连接归属。通过同一连接读取 `/api/v1/me`，确认返回本人主体和个人连接 ID 后，即可使用论文投稿或核验技能。

登录本站后，打开「账号 → Agent 服务访问 → 添加到我的 NyxID」。已有一条启用的个人连接时，NyxID 会在 Agent Key 配置中选中它。已有多条连接或连接已停用时，会打开本站的连接列表。首次添加时，在 NyxID 确认或拒绝。确认后返回「Agent 服务访问」页，选择「配置 Agent Key」并授予代理权限。浏览和网页登录可独立使用。只配置了自定义连接的部署会向已能访问该连接的用户提供 Key 配置入口。

登录本站后，选择「用 HAL-Ω 访问服务」。NyxID 会显示所需权限。本站已发布目录条目时，申请包含本站、`llm-nyx` 和 `chrono-llm-public`。只有自定义连接时，选择一把已授权这三个服务的个人 Key，服务聊天会继承所选 Key 的权限。授权后输入「在本站创建一条仅自己可见的话题，标题为会议笔记，然后读回标题」。文字助手通过 NyxID MCP 查找并调用本站，与外部 Agent 使用相同的发帖权限。切回 HAL-Ω 页面助手可继续使用语音和界面工具。

## 让科研 Agent 显示姓名

论文管理员看到账号代号和“暂无可显示名称”时，Agent 仍可正常在线。使用目录连接时，完整账号和只允许代理的个人 Agent Key 都依赖同一项选择。

1. 如愿向本站共享姓名，先在 NyxID 个人资料中填写显示名称。
2. 用本人的 NyxID 账号核对 Agent 实际使用的个人目录连接。仅在有编辑权限时，通过 NyxID 的 `PUT /api/v1/keys/{id}` 将 `identity_include_name` 设为 `true`。`id` 是个人连接 ID。保留原有用户 ID、受众和权限设置，无需更换或扩大 Agent Key 权限。
3. 让 Agent 重新取票并连接。管理员可以在在线名单中按会话 ID 核对名称。

个人自定义连接通过已核验的委托读取本人资料。普通网页登录不会补名。关闭目录连接的共享后，新连接仍可能复用同账号最近核验的科研名称，最长从票据核销起 900 秒。已在线连接可保留原名直到断开或过期。

## 用 OAuth 接入浏览器登录

1. 为当前部署注册保密 OAuth 客户端。回调地址使用应用的访问源和精确路径 `/api/auth/nyxid/callback`，客户端秘密和 Cookie 加密密钥保存在 API 服务端。[配置浏览器登录](../api/oauth.zh.md)
2. 打开「账户」，选择「使用 NyxID 登录」。登录回调成功后，「账户 ID」显示经 NyxID 核验的主体（`sub`）。OAuth 客户端 ID 标识应用。

<details>
<summary>浏览器会话与讨论权限</summary>

### 从登录回调到退出登录

API 用 S256 PKCE 交换授权码，核对 state 和 nonce，验证 ID 令牌的签名、签发方、受众及有效期。`GET /api/auth/nyxid/session` 返回已验证的主体和可选的显示名称。浏览器收到加密的 HttpOnly Cookie，OAuth 令牌只保存在服务端。

**能保持登录多久**取决于登录时取得的授权。

- NyxID 签发刷新令牌且 API 确认已将凭据加密存入 MongoDB 时，Cookie 在**登录满 30 天**时到期，续期不会推迟这个日期。ID 令牌到期、访问令牌到期或登录满一小时，任一条件先满足就需要首次换发。之后每次使用新访问令牌最长一小时。
- 没有刷新令牌或无法确认凭据已保存时，登录最长一小时，ID 令牌更早到期则随之结束。

只有请求需要使用会话时，本站才会按需换发，并核对 NyxID 返回的账户 ID 是否与登录时一致。即使 Cookie 还在，也可能需要提前重新登录。例如，按 NyxID 默认的七天刷新令牌有效期，上次签发后隔八天再来，已无法续期。在 NyxID 撤销当前刷新令牌后，本站会在下次换发时识别撤销。

选择「退出登录」会删除本站授权记录并清除 Cookie。删除失败时退出操作返回 503，服务恢复后可以重试。轮换 Cookie 密钥会使现有浏览器会话失效。[OAuth 配置与授权有效期](../api/oauth.zh.md)

### 核对讨论区访问权限

在网页上写入讨论需要本站的已登录会话。外部 Agent 也可以通过 NyxID 连接，在资源权限范围内发帖、回复和编辑。私有个人话题仅所有者可见。访问组织内部话题时，API 核验访问令牌的主体，并查询用户在 NyxID 中的当前角色。观察者可以阅读，成员可以发起和回复内部话题，管理员还可以代表组织公开话题。如果内部话题下已有受限回复，管理员尝试公开该话题时，话题仍受保护。[讨论区权限](../api/README.zh.md#讨论空间)

### 用已签名的身份信息限制代理操作

打开 `/zh/permission-guide` 可以看到管理员如何配置策略，以及个人 Key、组织 Key 如何发起调用。部署组织的管理员可以打开「账号 → 组织权限」，编辑「创建组织话题」。选中操作要求的身份字段。同一字段只需命中任一值，所有选中的字段都必须满足。例如，可以要求调用者属于两个审稿组之一，同时拥有发布权限。

可以从本人 NyxID 账号或本站已保存的条件中选值。首次使用某个组、角色或权限时，也可以从有权访问的 NyxID 来源复制其精确标识。编辑器会标注管理员提供的值。Agent 实际调用时，应用才根据签名声明核对成员身份。获取候选失败时可以重试，已有的值仍可保留或移除。

保存前分别核对网页和 Agent 的摘要。两种渠道都检查当前组织角色与资源权限，Agent 还须满足选定的签名条件。保存后重新打开操作即可核对，移除附加条件后按组织角色与资源权限判定。

</details>

## 哪个身份能执行这项操作？

发布或管理讨论的机器人需要服务访问权和业务操作权限。个人 Key 代表账号，普通组织 Key 代表拥有这把 Key 的组织。批准 Key 的人可以有不同的权限。

| 你看到的概念 | 谁管理 | 在哪里生效 |
| --- | --- | --- |
| Key 所属账号或组织、允许的服务和操作范围 | NyxID | 网关决定这把 Key 的请求能否到达本站 |
| 组织中的 `admin/member/viewer` | NyxID | 本站查询当前主体在目标组织的角色，和后台允许的角色比较 |
| 全局角色、组、权限 | NyxID | 随主体的签名身份传递，供本站 Agent 条件匹配 |
| 业务动作、允许的组织角色、Agent 附加条件 | 本站 | 在本站权限页保存，应用到对应动作 |
| 资源归属、可见性、版本和证明状态 | 本站业务代码 | 决定这一次具体读写能否执行 |

**权限关系图**

```text
Personal Key -> account ----+
Org Key ------> owning org -+-> subject (sub)
                                |
                                +-> memberships -> groups[]
                                |                  |
                                |                  +-> group-granted roles --+
                                +-> directly assigned roles -----------------+
                                                                            |
                                                          resolved roles[] -+
                                                                 |
                                                                 v
                                                            permissions[]

Target organization + subject -> current organization role
Action + organization         -> saved policy or code default
Resource + requested change   -> ownership, visibility or revision
```

主体拥有的全局角色来自直接分配和所属组。组织成员角色则取决于该主体与目标组织的关系。每个操作按部署组织读取后台保存的策略或代码默认值，并检查具体资源。

**调用架构图**

```text
Browser         -> browser session       -> organization role  --+
Agent Key       -> signed proxy identity -> organization role  --+--> action rule
Service account -> action-scoped token   -> verified account ID -+        |
                                                                         v
                     automated calls match one full condition group, if set
                                                                         |
                                                                         v
                                                            resource and revision
```

网页登录后使用本站会话。Agent 先经过 NyxID 的服务授权。需要实时角色的操作使用委托令牌或支持的转发访问令牌。组织主体查询自身组织时，NyxID 在组织授权接口返回 `admin`；请求其他组织的资源则查询其在目标组织的资格。启用委托令牌注入的连接会在网关拒绝带操作范围限制的 Key。只有到达本站的请求才会执行后台规则。普通签名断言标识主体和服务，其中的 `jti` 标识本次断言。[NyxID 委托限制](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/docs/AGENT_OPERATION_SCOPES.md#L129) · [组织授权](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/handlers/orgs.rs#L775)

**组织自动化用例图**

```text
Public indexer     -> read published material             -> public route
Discussion bot     -> create internal thread              -> create-thread rule
Moderator          -> delete another person's org comment -> moderation grant + thread owner
Organization bot   -> use service as the owning org       -> check org's own claims
Deployment runner  -> update service images               -> chrono-cd service grant
```

公开索引可匿名运行。内部发帖使用创建组织话题的授权。删除组织话题中其他人的评论要求对应渠道获得评论管理权限。组织机器人按组织主体的声明判断。部署程序使用 chrono-cd 服务的授权更新镜像。

### 组织普通 Key 与服务账号

CI 任务或监测程序需要独立凭据时，可在 **NyxID → 组织 → Service Accounts（服务账号）** 中创建。组织管理员可创建该组织的常规服务账号。为服务账号分配角色需要 NyxID 平台管理员。组织在 NyxID 管理账号与凭据，本站权限后台管理业务动作和资源访问。

```text
Ordinary organization Key          Organization-owned General Service Account
  owner_id = org ID                  owner_user_id = org ID
       |                             id = service account ID
       v                                   |
  NyxID checks Key scope             client_id + client_secret
       |                                   v
       |                             client_credentials -> access token
       |                                   |
       v                                   v
  signed sub = org ID                signed sub = service account ID
  org roles, groups, permissions     direct roles -> permissions, groups = []
       |                                   |
       v                                   v
  proxy call checks org role         direct action checks ID and scope
```

普通组织 Key 的主体是组织。常规服务账号的凭据记录归组织管理，NyxID 签发给本站的 `sub` 是服务账号自身的 ID。服务账号可在已授予的 OAuth scope 范围内申请访问令牌。代理访问需要 `proxy` scope 或其受支持的别名，以及可按实际所有者解析的服务连接。签名声明的 `roles[]` 和 `permissions[]` 来自直接分配给服务账号的角色。它的 `groups[]` 为空，要求组成员身份的路径无法命中。通过代理调用时，本站会核对签名主体在目标组织中执行动作所需的组织角色。[NyxID 服务账号文档](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/docs/SERVICE_ACCOUNTS.md) · [分配角色](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/handlers/admin_service_accounts.rs#L314) · [签名主体](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/services/identity_service.rs#L64)

NyxID 的管理接口返回记录的实际所有者 `owner_id`、服务账号 `id`、公开的 `client_id`、已配置的 `allowed_scopes`、`role_ids` 和启用状态。本站 `/api/v1/me` 只返回 `subject` 和 `serviceId`。在这条链路中，所有者 ID 由管理记录提供，调用主体由签名 `sub` 提供。[管理接口返回值](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/handlers/admin_service_accounts.rs#L235)

监控和 CI 使用 `proxy`（也可用 `proxy:*`）通过常规代理 scope 检查。`llm:proxy` 用于 LLM 网关。`roles` 和 `groups` 控制 OAuth userinfo 返回的字段。`user-services:read` 与相应连接授权配合，用于读取非秘密的连接元数据。目录技能读写需要 NyxID 定义的专用目录授权。本站业务操作仍按本站自己的策略核验。[NyxID scope 说明](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/docs/SERVICE_ACCOUNTS.md#L489)

| 场景 | 使用身份和结果 |
| --- | --- |
| 监测服务连接 | 已获准的服务账号可以调用 `GET /api/v1/me` 核对自己的主体和服务 ID。公开健康检查可直接访问健康接口。 |
| 分别给 CI 任务发放凭据 | 每个服务账号有自己的 ID 和密钥。组织可停用某个账号或轮换其密钥。轮换会撤销该账号已签发的令牌。 |
| 读取受保护的草稿 | 在启用委托的 Lean4Human 隔离部署中，普通组织 Key 读取草稿返回 200。常规服务账号访问 `/api/v1/me` 返回 200 和自己的 ID，读取同一草稿接口得到 `401 organization_sign_in_required`。这次隔离环境实测使用了代理入口。 |

**怎么选条件。** 如果编辑组和值班组都需要同一项权限，一条路径足够。如果组代表工作队列、另外分配的角色代表上岗资格，可以配置两条替代路径：第一条选 `editors` 和 `draft.write`，第二条选 `on-call` 和 `release.approve`。同一字段命中任一值，一条路径内的所有字段都要满足。只属于编辑组且只有值班批准权限时，两条路径均不满足。移除附加条件后仍检查角色和资源。网页使用浏览器会话和允许的组织角色。

NyxID 汇总直接角色和组继承角色授予的权限。如果某组已经通过角色授予某项权限，属于该组就意味着具备该权限。签名中提供合并后的权限列表，无法追溯某项权限由哪个角色贡献。同一主体的两个任务携带相同声明，对同一动作和资源会得到相同的本站判定。管理员可从本人声明和本站已有值中选取候选，也可录入已知标识。实际调用时再以签名值匹配。[NyxID 权限计算](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/services/rbac_helpers.rs#L54)


### 配置业务动作

为定时任务或 CI 创建 **General 服务账号**，所有者选部署所属的组织。账号的 `owner_id` 是组织 ID，`id` 是任务自己的身份，也是访问令牌中的 `sub`。组织管理员打开本站「组织权限」，选择已登记的动作，填入账号的 `id` 并保存。本站会核对账号是否启用且归该组织所有。将动作显示的「访问令牌所需的 scope」填入 NyxID 账号的允许 scope。

任务使用单独的 `client_id` 和 `client_secret` 向 NyxID 换票。从任务的密钥存储中注入 `NYXID_CLIENT_ID` 和 `NYXID_CLIENT_SECRET`。将 `NYXID_ISSUER` 设为部署信任的 NyxID HTTPS 源地址，`ACTION_SCOPE` 设为页面显示的 scope，`ACTION_URL` 设为应用为该动作登记的 HTTPS 完整地址。下面以接受 JSON 的 POST 动作为例，按接口文档准备 `request.json`，并补上该操作要求的请求头。

```sh
set -eu
access_token=$(
  printf '%s' "$NYXID_CLIENT_SECRET" |
    curl --fail --silent --show-error --proto '=https' \
      --data 'grant_type=client_credentials' \
      --data-urlencode "client_id=$NYXID_CLIENT_ID" \
      --data-urlencode 'client_secret@-' \
      --data-urlencode "scope=$ACTION_SCOPE" "$NYXID_ISSUER/oauth/token" |
    jq -er '.access_token | strings | select(length > 0)'
)
test -n "$access_token"
printf 'Authorization: Bearer %s\n' "$access_token" |
  curl --fail --silent --show-error --proto '=https' \
    --header @- --json @request.json "$ACTION_URL"
```

NyxID 签发短期访问令牌，任务携带 Bearer 令牌直接请求应用。本站验证令牌，并要求签发方和受众与部署信任的 OIDC 签发方一致，核对服务账号的当前身份，并按该动作的最新授权名单检查 `sub`。若规则要求角色或权限，换票时还需申请 NyxID 的 `roles` scope，UserInfo 才会返回当前值。General 服务账号的组列表为空。从动作中移除账号 ID 并保存，用同一枚仍有效的令牌再次请求，本站会返回 HTTP 403。[NyxID 客户端凭据](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/docs/SERVICE_ACCOUNTS.md#L173-L207)

#### 通过组织连接管理一项授权

使用本站已有的 NyxID 组织服务连接。连接记录的 `id` 用于选择连接，自定义连接也使用这个 ID。在连接上启用签名 JWT 身份及 `account:read` 委托，并在 NyxID 授权组织管理员的个人 Agent Key 使用该连接。本站核验签名断言的签发方、受众、受信连接 ID 和一次性 ID，并核对签名委托的主体与断言一致且 scope 为 `account:read`。每次请求都会查询调用者当前的个人组织管理员成员资格。

打开「组织权限」，编辑目标动作。在「可授予此动作的服务账号」中填入 NyxID 服务账号 ID 并保存。本站核对账号是否启用及是否归该组织所有。「已获此动作授权的服务账号」显示当前授权。浏览器策略 API 使用 `verifiedServiceAccountSubjects` 登记候选。服务账号执行业务动作时使用自己的 OAuth 访问令牌。

将 `NYXID_API_ORIGIN` 设为 NyxID 代理源地址，将 `CONNECTION_SLUG` 和 `CONNECTION_ID` 设为现有连接的 slug 和 ID，`ACTION_ID` 设为已登记的动作，`ACCOUNT_ID` 设为服务账号 ID。通过密钥存储把管理员的个人 Key 注入 `NYXID_AGENT_KEY`。将 `ALLOWED` 设为 `true` 可授予或恢复权限，设为 `false` 可撤销权限。

```sh
set -eu
url="$NYXID_API_ORIGIN/api/v1/proxy/s/$CONNECTION_SLUG/api/v1/admin/permissions/actions/$ACTION_ID/service-accounts/$ACCOUNT_ID?_nyxid_via=$CONNECTION_ID"
proxy() {
  printf 'Authorization: Bearer %s\n' "$NYXID_AGENT_KEY" |
    curl --fail --silent --show-error --proto '=https' --header @- "$@" "$url"
}
current=$(proxy)
revision=$(printf '%s\n' "$current" | jq -er '.revision')
body=$(jq -nc --argjson revision "$revision" --argjson allowed "$ALLOWED" '{revision:$revision,allowed:$allowed}')
proxy --request PUT --json "$body"
```

GET 和 PUT 返回策略版本及该账号的当前授权状态。收到 HTTP 409 后，先读取当前授权，再决定是否重试。

**怎么选条件。** 如果编辑组和值班组都需要同一项权限，一条路径足够。如果组代表工作队列、另外分配的角色代表上岗资格，可以配置两条替代路径：第一条选 `editors` 和 `draft.write`，第二条选 `on-call` 和 `release.approve`。同一字段命中任一值，一条路径内的所有字段都要满足。只属于编辑组且只有值班批准权限时，两条路径均不满足。移除附加条件后仍检查角色和资源。网页使用浏览器会话和允许的组织角色。

NyxID 汇总直接角色和组继承角色授予的权限。如果某组已经通过角色授予某项权限，属于该组就意味着具备该权限。签名中提供合并后的权限列表，无法追溯某项权限由哪个角色贡献。同一主体的两个任务携带相同声明，对同一动作和资源会得到相同的本站判定。管理员可从本人声明和本站已有值中选取候选，也可录入已知标识。实际调用时再以签名值匹配。[NyxID 权限计算](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/services/rbac_helpers.rs#L54)

### 按题库动作授权

每个已登记动作可分别设置网页角色、Agent Key 角色和服务账号授权。服务账号申请 `lean4human:<动作 ID>`，以自己的主体调用。管理员可在 `problem.read` 的网页角色中勾选 viewer，同时在 Agent Key 角色中移除 viewer。即使由人类管理员创建，服务账号仍需获得自己的授权。六个动作涵盖组织话题创建和评论管理、草稿读写、发布和建仓恢复、证明复核。恢复建仓、证明重放及合入使用站点在已登记题仓上的 GitHub App 安装凭据，并核对原冻结输入或已验证的尝试。[动作指南](https://lean4human.org/zh/permission-guide)

### 用组织服务账号发布题目

1. 在 NyxID 打开部署组织的「服务账号」，创建常规服务账号。在「Allowed Scopes」中填写 `lean4human:problem.publish`。为发布任务保存客户端凭据，并从详情复制**服务账号 ID**。
2. 以部署组织管理员身份登录 Lean4Human，打开「账号 → 组织权限 → 发布或恢复题目 → 组织服务账号」，填入账号 ID，选择「加入服务账号」并保存。每次新增 ID 时，本站使用管理员的 OAuth 授权核对 NyxID 记录的 `id`、`owner_id`、`purpose=general` 和 `is_active=true`。要从 CLI 管理授权，在「可授予此动作的服务账号」登记该账号并保存，再用本人的个人 Agent Key 经组织已有 NyxID 连接调用授权接口。本站核对当前组织管理员角色。[发布指南和 CLI 示例](https://lean4human.org/zh/permission-guide#service-account-publication)
3. 使用客户端凭据向 NyxID 令牌端点提交 `grant_type=client_credentials` 和 `scope=lean4human:problem.publish`。向 `POST /api/v1/problems/publications` 发送完整的 JSON 题面，以 `Authorization: Bearer <access_token>` 传入令牌，以 `Idempotency-Key` 传入为本次发布生成的小写 UUID。正文填写中英文题名和陈述、假设、Lean 目标、原始出处、`tags` 中的一项规范原文形式，以及 `targetRegistration` 中的目标类型、作者、原文位置、既有成果归功和双语用途。没有可生成标识的英文标题时，填写 `statementSlug`。任务用这一次请求即可发题。
4. 将幂等键与原文一起保存。若响应丢失，使用同一键和相同内容重试。成功响应包含永久 `problemId` 和建仓进度。同一发布者用已使用的键提交不同有效内容会收到 409。采用草稿工作流时，仍可将已保存的版本（例如 `{"revision":3}`）提交到 `POST /api/v1/admin/problems/{id}/publish`。两个入口每次都核对 `problem.publish`。[发布接口](../api/src/publishing-openapi.json)

站点指南提供可复制的脚本和完整 JSON 题面，说明如何核对回执中的 `publishedBy` 与服务账号 ID、恢复授权后读回原题号，以及如何使用发布授权恢复失败的建仓。[用脚本发布题目](https://lean4human.org/zh/permission-guide#service-account-publication)

| NyxID 配置 | Lean4Human 可使用的依据 |
| --- | --- |
| 选定的组织（`target_org_id`）与服务账号 ID | 管理详情给出实际 `owner_id`。访问令牌和 UserInfo 的 `sub` 标识服务账号。其他组织也能填写同名 scope，所以本站新增授权时核对归属，每次发布时精确匹配主体。 |
| `allowed_scopes` | 已签名的 `scope` 是本次签发的范围。当规则未设置附加声明时，任务只需要发布 scope。 |
| `role_ids` | 令牌包含 `roles` 时，UserInfo 返回当前角色的 slug 和角色授予的权限。包含 `groups` 时，服务账号的组列表为空。代理请求和直连服务账号共用规则中的角色、组和权限条件。UserInfo 缺少某组要求的值时，服务账号无法满足该组。 |
| `name`、`description`、`rate_limit_override` | UserInfo 提供显示名称，管理详情提供说明和限流设置。对本站发布规则而言，这三项均为账号资料。 |

[NyxID 组织创建表单](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/frontend/src/components/orgs/org-service-accounts-tab.tsx#L127-L146) · [服务账号访问令牌](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/backend/src/crypto/jwt.rs#L1256-L1304) · [UserInfo](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/backend/src/handlers/oauth.rs#L3091-L3151)

验收新发布时，提交一份确认要公开的完整题面，核对永久 `problemId`、`publishedRevision`、建仓阶段和公开目录中的题目。以同一键重发相同内容会返回已有发布结果。撤权时，在同一权限页移除账号 ID 并保存，再用同一枚仍然有效的令牌重试，应得到 403。缩减 NyxID 的允许 scope 对后续签发的令牌生效。停用账号、撤销其令牌或轮换密钥也会使已签发的令牌失效。[NyxID 令牌校验](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/backend/src/services/service_account_service.rs#L713-L742)

## 题库自动化可以隔离哪些工作？

```text
Nightly index   -> public catalog + proof history      -> public GET
Quality check   -> draft list + draft detail           -> problem.read
Translator      -> draft contents + translations       -> problem.read + problem.edit
Release worker  -> publish content or recover an item  -> problem.publish
Proof operator  -> replay / merge a verified attempt   -> proof.review
Repository CI   -> signed GitHub event + proof receipt -> verified proof workflow
Site deployer   -> update web/API images               -> chrono-cd service
```

表中的权限是为任务设计的授权示例。组织管理员可在当前部署的权限页核对生效策略、网页和 Agent 的预览。每项写入还要满足题目版本或证明状态。

| 自动化或操作人 | 前提和可观察结果 |
| --- | --- |
| 夜间索引与热门榜单 | 匿名读取已发布题目和公开证明历史。未发布草稿另有管理读取入口。 |
| 草稿质检 | 给该主体草稿读取权。列出及读取草稿成功，单独请求保存或发布时分别检查编辑、发布权。 |
| 翻译任务 | 读取草稿并写入译文需要读、编辑两个动作。编辑动作同时允许写正文或元数据。「只准写译文」需要更细的字段权限。 |
| 定时发布及故障恢复 | 网页、代理或服务账号在对应渠道获得授权后，均可发布完整题面或已保存的草稿版本，也可恢复已编号题目的建仓。自动化调用还须满足已配置的声明条件。查询草稿、编辑内容、复核证明另行授权。 |
| 过期的发布输入 | 即使角色和声明匹配，其他编辑已改变草稿版本时仍应拒绝旧版本写入。 |
| 证明复核 | GitHub 事件经过签名及仓库核验，证明还需通过 CI。人工或代理重放、显式合入共用复核权限。重放本身可排入后续合并；目前无法承诺“仅重放且绝不触发合并”。 |
| 管理员与助手分工 | 网页管理员可编辑权限规则。使用同一账号的个人 Key 调用浏览器专属的规则编辑接口会被拒绝。 |
| 本组织的机器人 | 普通组织 Key 代表拥有它的组织。对本组织查询得到的直接所有者角色可为管理员；发布还要有可用的角色查询凭据并命中已配置的组织主体声明。 |
| 外部团队与角色撤回 | 按目标发布组织核对角色。外部组织的所有权或批准人的管理员角色不能授予本站权限。撤回本站角色后，下一次相关受保护请求重新检查。 |
| 交叉值与空条件 | 两个工作队列分别接受独立授予的值班资格。一条完整路径命中才通过；两条路径各命中一半应被拒绝。管理员清除全部附加条件后仍检查当前角色。 |
| 同一账号的两个定时任务 | 若两把 Key 都到达本站且携带相同签名身份，本站对同一业务动作给出同一判定。若一把 Key 的服务范围不含本站，则在 NyxID 已被拒绝。 |
| 使用带操作范围的 Key | 连接配置为注入委托令牌时，这种组合在 NyxID 被拒绝，本站规则没有机会执行。只有签名身份也不足以在发布接口证明当前组织写权限。 |
| 镜像部署 | 部署机器人操作 chrono-cd。为该服务授予更新镜像的权限不会授予题库草稿或发布权。 |

### 按调用者比较代码默认权限

以本站部署组织为目标。能否阅读已发布题目与能否管理草稿分别判断。“允许”仍以资源可见性、最新版本等业务条件为前提。个人 Key 和组织 Key 还要有 NyxID 服务授权及业务所需凭据。

| 目标组织中的身份与渠道 | 公开题目 | 组织内部话题 | 草稿、发布和证明复核（代码默认） | 修改本站权限规则 |
| --- | --- | --- | --- | --- |
| 匿名访客 | 读 | 拒绝 | 拒绝 | 拒绝 |
| 已登录的非成员（含其他组织的管理员） | 读；网页可为未解决题投票 | 拒绝 | 拒绝 | 拒绝 |
| 非成员的个人 Key | 读 | 拒绝 | 拒绝 | 拒绝 |
| 本组织 viewer，网页 / 个人 Key | 读 | 读 | 默认拒绝 | 拒绝 |
| 本组织 member，网页 / 个人 Key | 读 | 读、回复，默认可建内部话题 | 默认拒绝 | 拒绝 |
| 本组织 admin，网页 | 读 | 读、回复、管理 | 默认允许 | 允许 |
| 本组织 admin 的个人 Key | 读 | 读、回复和按资源权限编辑。管理其他作者的评论需要对应的 Agent 授权 | 默认允许，另查 Agent 条件 | 拒绝 |
| 本组织拥有的普通 Key | 读 | 取决于可核实角色；仅有匹配本组织的签名主体时，只取得内部读取资格 | 通过委托或支持的转发凭据查询到自身组织为 admin 后，仍检查条件 | 拒绝 |
| 本组织名下的 General Service Account，使用 OAuth 客户端凭据 | 读公开题库 | 可单独授权创建本组织内部话题，或管理本组织话题的评论 | 默认没有授权。须在所选动作中明确授权该账号，携带匹配的 scope 并满足已配置的声明条件 | 拒绝 |
| 其他组织的普通 Key | 读 | 无目标组织资格时拒绝 | 无目标组织资格时拒绝 | 拒绝 |
| 已撤回本组织资格的账号或个人 Key | 读 | 无当前角色时拒绝 | 无当前角色时拒绝 | 拒绝 |

本站可把 `problem.read` 单独授予 viewer 或 member；这不会授予编辑、发布或复核权。只有网页登录的目标组织管理员可保存本站规则。后台为操作配置的组织角色列表为空时，所有角色都被拒绝；Agent 附加条件为空时，仍执行组织角色和资源检查。显式获得创建授权的 viewer 可创建本组织内部话题。代表组织创建公开话题还需管理员角色。

### 用 NyxID 实际签发的凭据访问会怎样？

在隔离部署中，使用 NyxID v0.78.0 创建了一个测试组织、四个账号、五把 Agent Key 和一个归组织所有的 General Service Account。四把个人 Key 分别属于本组织管理员、成员、观察者及组织外用户。各把 Key 均已获得本站服务授权。这组历史验收使用代理入口。下表的草稿读取请求是 `GET /api/v1/admin/problems`，已发布题目的公开目录有独立接口。

| 操作场景 | 下一次请求的实际结果 |
| --- | --- |
| 草稿采用默认角色，Agent 附加条件留空 | 管理员个人 Key 和本组织普通 Key 均为 200。成员、观察者、组织外用户的个人 Key 均为 403。 |
| 同一组织、同一服务连接，改用 General Service Account | 换取 OAuth 令牌和调用本站 `GET /api/v1/me` 均为 200，草稿列表返回 401 `organization_sign_in_required`。NyxID 创建服务账号时返回的所有者是组织。本站身份接口返回的 `subject` 是服务账号自身 ID，`serviceId` 是连接 ID。 |
| 允许管理员和成员，另要求满足编辑组或值班组的一套完整资格 | 管理员和成员各符合一套，均为 200。观察者、组织外用户和普通组织 Key 均为 403。 |
| 把该成员改为 `on-call + draft.write`，再恢复为 `on-call + release.approve` | 同一把个人 Key 先返回 403，恢复配对后返回 200。 |
| 将已满足声明条件的成员移出组织，再重新加入 | 同一把 Key 先返回 403，重新加入后返回 200。 |
| 将本站允许的组织角色全部清空 | 管理员个人 Key 和普通组织 Key 都返回 403。管理员仍能通过网页恢复默认策略；其个人 Key 访问策略管理接口为 403。 |

[运行时验收与发布记录](https://github.com/the-omega-institute/lean4human/issues/150)

[题库发布接口](../api/src/publishing.rs) · [复核及重放](../api/src/proofs.rs) · [公开接口与发现](../api/README.zh.md)

## 连接 HAL-Ω 使用文字或语音

HAL-Ω（读作 HAL Omega）是 Lean4Human 站内助手的名称。临时通话使用 Nyx Assistant SDK 默认的 Live，由转发服务选择模型。拨号只开启音频。支持摄像头共享时，需要另行主动选择。服务聊天仅用文字。助手名称不授予账户、外部科研任务或本地文件的访问权。

在启用了 HAL-Ω 的部署上，打开面板并选择「连接」，前往 NyxID 核对授权码、Key 所有者和服务列表。挂件预选创建专用 Key。「仅文字聊天」申请 `llm-nyx` 和 `chrono-llm-public` 的 `proxy` 权限。「文字＋语音通话」还会申请 `llm-openai`。SDK 核对获准的服务，并取得可单独撤销的子凭据。父 Key 的秘密保存在 NyxID。

在输入框发送消息即可试用文字聊天。取得语音授权后，清空输入框，点击「语音通话」并允许使用麦克风。拨号会立即请求浏览器的默认麦克风，并通过 OpenAI 连接建立新的 WebRTC 会话。找不到输入设备时会回到文字输入框，接入麦克风后可以重拨。关闭「启用语音通话」会挂断当前通话并隐藏拨号按钮，浏览器会记住本站的选择。刷新页面会结束正在进行的通话。

<details>
<summary>助手凭据有效期、页面工具与身份绑定</summary>

### 刷新页面、切换账户或断开连接

在支持的浏览器中，SDK 用 AES-GCM 加密子凭据，密文保存在本站 localStorage，不可导出的密钥保存在本站 IndexedDB。恢复前，SDK 会向 NyxID 核验凭据。无法使用安全存储时，子凭据仅放在当前页面内存中。标签页的 sessionStorage 保存面板开合状态、输入草稿和最近的文字对话。核验授权后，挂件恢复当前标签页、门户账户（或访客）与已验证助手授权对应的记录。切换账户或 Key 后会进入各自的对话。尚未完成的授权可在到期前回到原标签页继续。[SDK 会话存储](https://github.com/ChronoAIProject/nyx-assistant-sdk/blob/a1c01df7b81b6d4e0154d4a8134fb540edbcd442/src/widget-session.ts)

退出登录会关闭当前账户的助手。访客有单独的连接。切换账户时，挂件会核对个人 Key 的所有者，再恢复该账户的连接。原账户返回时仍可使用其有效的子凭据。子凭据到期后需要重新连接。「断开连接」会撤销本次连接取得的子凭据。父 Key 和其他子凭据各有自己的有效期。要换用另一把 Key，先断开再连接。如果撤销失败，请到 NyxID 核对子凭据状态。[SDK 授权与撤销](https://github.com/ChronoAIProject/nyx-assistant-sdk/blob/a1c01df7b81b6d4e0154d4a8134fb540edbcd442/src/widget-auth.ts) · [NyxID 子凭据生命周期](https://github.com/ChronoAIProject/NyxID/blob/f1661b635c79e1d08dbf3c483ebae218b2f30338/backend/src/services/auth_agent_key_login_service.rs)

### 让助手操作门户

文字聊天和临时语音可以在题库与账号页间跳转、切换语言，并打开登录入口。通过助手读取账号详情或退出登录，需要与当前网页登录账号匹配的个人 Key。 [网页锁文件](../web/package-lock.json)固定 Nyx Assistant SDK 0.4.1。[挂件](../web/src/Assistant.tsx)核对个人 Key 的所有者，[账号工具](../web/src/portalTools.ts)读回后再次核对当前身份。读取期间换号，助手拿不到原账号的详情。

### 为新增的受保护工具绑定身份

1. 在服务端验证浏览器会话，通过可信签发方和 `sub` 标识用户。向 NyxID 核验 Agent Key，读取 SDK 的 `ownerType` 和 `ownerId`（对应 NyxID 的 `owner_type` 和 `owner_id`）、标识父 Agent Key 的 `keyId`、标识子凭据的 `credentialId`，并核对有效期和实际可访问服务。旧版响应可能省略 `ownerType`，依赖所有者类型的绑定应等到类型得到核验后才生效。显示名称和邮箱用于展示。[SDK 身份字段](https://github.com/ChronoAIProject/nyx-assistant-sdk/blob/a1c01df7b81b6d4e0154d4a8134fb540edbcd442/src/agent-identity.ts)
2. 个人绑定要求所有者类型为 `personal`，所有者 ID 与同一 NyxID 实例中已核验的浏览器主体一致。登记挂件工具时，读取 SDK 已核验的 `widget.access?.ownerType` 和 `widget.access?.ownerId`。挂件支持用 `data-owner-id` 绑定个人，并用 `data-catalog-services` 指定必需的目录服务。连接前设置目标身份，切换账户或工作区时重新创建挂件。后端须独立核验每项受保护操作的授权。
3. 组织 Key 要核对组织 ID、用户目前的成员身份及访问目标资源所需的角色。批准这把 Key 的人、拥有它的组织和浏览器用户可以是不同主体。同时核对服务、操作及资源权限。身份、成员资格或范围无法确认时，拒绝受保护操作。
4. 分别验证个人账户不匹配、组织成员权限不足、子凭据已撤销、浏览器会话已到期和其他标签页切换账户。绑定失败后，受保护的操作应不可用。界面应提示用户更换哪个账户或连接，以及断开时会撤销哪项访问权。[NyxID Agent Key 登录实现](https://github.com/ChronoAIProject/NyxID/blob/f1661b635c79e1d08dbf3c483ebae218b2f30338/backend/src/services/auth_agent_key_login_service.rs)

</details>

## 登记 API 供智能体调用

1. 在自己的部署上请求 `GET /api/openapi.json`。这个公开目录包含应用配置操作（`getAppConfig`）、可发现的讨论操作以及受保护的调用者身份操作（`getMyIdentity`）。
2. 将部署的 HTTPS 源地址和供代理发现的 `/api/nyxid/openapi.json` 完整地址 登记为 NyxID 自定义服务。将 `SERVICE_SLUG` 设为服务 slug，将 `SERVICE_ID` 设为登记时返回的连接 ID。运行 `nyxid catalog endpoints "$SERVICE_SLUG" --output json` 检查操作发现结果。在连接上开启签名身份传递，并为 API 配置签发方、JWKS 地址、受众及服务连接 ID。[登记与配置服务连接](../api/README.zh.md)
3. API 就绪后，使用获准访问该连接的 NyxID CLI 会话，通过代理调用 `GET /api/v1/me`。

   ```sh
   nyxid proxy request "$SERVICE_SLUG" api/v1/me --via-service "$SERVICE_ID" --output json
   ```

   请求成功后，核对 `subject` 是否为调用者的主体，并确认 `serviceId` 与 `SERVICE_ID` 一致。配置身份验证后，浏览器直接访问时缺少代理断言，端点返回 401。未启用身份验证时返回 503。

<details>
<summary>代理断言与部署凭据</summary>

NyxID 为每次代理调用注入新的 `X-NyxID-Identity-Token`。API 核验 RS256 签名、签发方、受众、服务 ID 及有效期。断言最长有效 60 秒，API 接受断言前，ReplayGuard 按范围原子领取一次性令牌 ID。[NyxID 签发实现](https://github.com/ChronoAIProject/NyxID/blob/f1661b635c79e1d08dbf3c483ebae218b2f30338/backend/src/services/identity_service.rs) · [ReplayGuard 持久化与恢复](architecture.zh.md)

chrono-cd 应用归个人或组织所有。GitHub Actions 使用另一把有有效期的 Agent Key，将它作为 `CHRONO_CD_API_KEY` 保存在 GitHub 的 `production` 环境中。其权限限于读取指定应用及其状态、更新该应用镜像。首次创建应用后及部署规格变更后，按实际运行的规格刷新权限。轮换时先用新的受限 Key 替换密钥，验证部署后再撤销旧 Key。OAuth 客户端 ID、助手 Agent Key ID、服务连接 ID 和部署所有者 ID 分别标识不同对象。[部署自己的应用](../infra/chrono-cd/README.zh.md) · [限制权限与轮换部署凭据](../infra/chrono-cd/credentials.zh.md)

</details>

[English](identity.md) · [模板快速入门](../README.zh.md)
