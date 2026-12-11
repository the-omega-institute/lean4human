# Lean4Human 形式化证明社区首版方案

管理员发布一道有明确数学含义的 Lean 命题，系统分配永久题号，并在 `lean4human` 组织下准备一个可直接提交证明的公开仓库。任何人都能在题库里找到它，用自己的 GitHub 账号提交 PR。CI 验证命题或其否定后，网站展示「已证明」或「已否证」及原始运行，并按 PR 作者的 GitHub 身份关联贡献。

管理员已在生产用更新后的模板建立 Detlefs 试点仓。固定命题问「四剩余类刻画是否存在反例」，已知反例 17 是这一命题成立的证据。复验保留反例和此前形式化工作的原作者署名。[开发路线图](https://github.com/the-omega-institute/lean4human/issues/4) · [新题准入 PR](https://github.com/lean4human/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/pull/1)

## 参与者会看到什么

| 入口 | 谁来用 | 页面上的内容和动作 |
| --- | --- | --- |
| 首页题库 | 匿名访客 | 默认展示待证明题，按编号或标题查找，切换查看已证明或已否证的题。每行显示题号、标题、状态和仓库链接。 |
| 题目详情 | 潜在贡献者 | 打开一个可分享的固定地址，看到数学原文、来源、假设、完整 Lean 陈述和目标版本。点击「参与证明」进入该题仓库的贡献说明，按说明 fork、编辑证明、提交 PR。 |
| 账户 | 参与者 | 使用现有 NyxID 登录，选择「绑定 GitHub」，授权后看到自己的 GitHub 用户名，以及哪些 PR 的哪次提交通过了证明验证。允许先做题后绑定。 |
| 管理员发布页 | 指定发布组织的现任 NyxID 管理员 | 填标题、数学陈述和来源，录入带必要 imports、定义、量词的 Lean 目标，保存草稿、预览、发布。发布后看到题号、建仓进度和具体失败步骤。 |
| 证明记录 | 所有读者 | 已证明和已否证的题链接到通过验证的确切提交、对应 PR 和 CI 运行，标明 GitHub 提交者、命题版本和验证时间。 |

## 一题一仓，如何编号和引用

新题的正式编号也是 GitHub 仓名。例如 `L4H-20261202-150401-7A3C-AddingZeroPreservesEveryNat` 描述「每个自然数加零后数值不变」。管理员预览英文短句、完整陈述和 Lean 目标，服务端在首次发布时冻结编号。[编号规范与验收](https://github.com/the-omega-institute/lean4human/issues/45)

编号复用草稿的 MongoDB ObjectId。日期与时分秒使用该 ID 的 UTC 创建时间，尾码从最后四个十六进制字符开始，以大写显示。同一秒内发生短码碰撞时，服务端向左多取两位并原子登记，最多可使用完整的 16 位尾部。重试读回已经登记的仓名。GitHub 仓名最多 100 个 ASCII 字符，管理员发布前可以调整英文短句。[发号与碰撞用例](https://github.com/the-omega-institute/lean4human/issues/46)

每个仓只固定一个命题 P。读者可提交 P 或 ¬P 的 Lean 证明。门户核对 CI 的原始回执、目标摘要、基线 SHA 和仓库数字 ID，再显示结论并链接到提交和运行。失败的尝试保留题目已有状态。学科、论文和定理位置可在题目说明里补充。实质改变量词、假设或结论时另开一题。[证明和否证](https://github.com/the-omega-institute/lean4human/issues/47) · [历史试点链接](https://github.com/the-omega-institute/lean4human/issues/48)

## 当前已有的能力和依赖

| 负责方 | 已核对的情况 | 首版需要交付 |
| --- | --- | --- |
| 本仓 `the-omega-institute/lean4human` | 已有 React/TypeScript 网页、Rust/Axum API、MongoDB、NyxID 浏览器会话、当前组织角色查询及账户页。产品 SPEC 已登记题目发布、公开题库、绑定与贡献。 | 在实际发布组织上验收编号题目的初始化、公开访问及证明回执。发布组织的 NyxID ID 由部署指定。 [应用登记](../.chrono-harness/FILEMAP.json) · [产品 SPEC](../spec/catalog.zh.md) |
| 证明模板维护者 | 门户从唯一上游模板的 `main` 生成题仓。题仓在受保护的默认分支运行标准 `.github/workflows/paper-proof.yml`。原文给出结论时登记为 `written-result`，原文提出问题时登记为 `open-question`。 | 在实际题仓验收首次解答文件检查及可追溯到原始运行的正证或否证回执。 [模板说明 #26](https://github.com/the-omega-institute/lean4human-prover-template/pull/26) · [文件检查 #21](https://github.com/the-omega-institute/lean4human-prover-template/issues/21) |
| GitHub App 与组织 | 模板已启用 Template repository。账户绑定复用现有 `lean4human` GitHub App 的 OAuth 配置。生产门户已部署逐仓签名 webhook 的配置和接收路径。App ID 为 `6015688`，目标安装 ID 为 `188026911`。 | 在试点核对安装对新仓的覆盖、实际投递和用户绑定。逐仓 webhook 使用现有安装权限。 [模板元数据](https://api.github.com/repos/the-omega-institute/lean4human-prover-template) · [App 元数据](https://api.github.com/apps/lean4human) · [安装设置](https://github.com/organizations/lean4human/settings/installations/188026911) |

## 管理员点击发布后

1. **冻结本次发布输入。** 服务端从会话取得管理员身份，实时核对配置的 NyxID 组织和 `admin` 角色。以草稿 ID 和版本作为发布幂等键，原子分配并绑定题号，保存发布人、原文、Lean 输入和模板版本。相同草稿的双击或两个并发请求均返回同一条发布记录。
2. **生成组织仓库。** API 用 App 私钥签发 JWT，换取指定安装的短期 token，再调用 `POST /repos/the-omega-institute/lean4human-prover-template/generate`。目标 `owner=lean4human`，仓名使用完整题号，公开，仅复制默认分支。记录 GitHub 返回的数字 repository ID、仓库地址和初始提交。该接口按模板当前默认分支生成，无法传入提交 SHA。比对新仓初始文件树与选定模板版本，确认使用的模板内容。 [模板生成 API](https://docs.github.com/en/rest/repos/repos#create-a-repository-using-a-template)
3. **把这个仓变成这道题。** 使用模板约定的初始化入口写入题号和发布输入，模板在固定 Lean 环境中检查目标为合法的封闭 `Prop`，生成待证基线。站点记录目标 ID、摘要、基线 SHA、目标文件和证明入口。题目页从该固定版本展示正式陈述。初始化完成和数学证明通过有各自的结果。
4. **开放参与。** 准入时，门户读回固定目标及 `main` 上生效的保护规则，再将题目以「待证明」展示在题库。规则要求 PR 和门户 App 签发的 `Lean4Human proof-only merge` 状态。贡献者从 fork 提交 `lean/proofs/<id>/Solution.lean` 及 `lean/proofs/<id>/Modules/` 下所需的 Lean 辅助文件。App 自动合入通过可信 CI 且仍可合并的证明或否证。首证落地后，首证作者或拥有该题仓写权限的用户可以继续提交更新，每个 PR 均须通过 CI。其他作者指向 `main` 的在途、新开和重开 PR 会被自动关闭。[题仓准入与合入规则](../api/proofs.md#stock-proof-receipts-and-protected-main)
5. **从已完成的步骤恢复。** 发布阶段和 GitHub 返回的对象 ID 随步骤落库。安装权限不足、Lean 类型错误时，后台列出失败步骤及可修正项。生成请求超时先按确定仓名和发布记录核对远端归属、来源与结果。证据清楚就接着初始化，结果未知则保留原请求待核对。遇到已有同名仓且无法证明归属时暂停该题，避免覆盖。初始化中断仍使用原题号和原仓。

## GitHub 绑定与贡献归属

用户在已登录的账户页通过现有 `lean4human` GitHub App 发起用户授权。API 将短时单次 `state` 和 PKCE 绑定到当前站内会话，回调时核对会话和授权码，再用用户 token 请求 `GET /user`。保存 NyxID 签发方和主体、GitHub 数字用户 ID，以及用于展示的 login。两侧都设唯一约束，绑定冲突时保护原关系。取得 ID 后即可结束使用该用户 token。API 服务端分别保存 App 私钥、用户授权的 client secret 和 webhook secret。[GitHub App 用户授权](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app) · [现有浏览器登录](../api/oauth.zh.md)

网站从 GitHub 的 PR 对象取得**作者数字 ID**，按这个 ID 关联当前绑定。用户先提交、之后注册时也能看到历史贡献，GitHub 改名后仍能匹配。解绑后解除站内关联，公开的 PR 和原 GitHub 署名保留。账户页按 PR 展示贡献，每条链接到实际通过的提交。

## CI 如何判定命题成立或不成立

采用命题模式的题仓固定一个命题 P。初始状态为「待证明」。可信 CI 验证 P 后为「已证明」，验证 ¬P 后为「已否证」。首次有效回执固定题目结论。题库、详情和证明历史展示同一结论，读者可在历史中查看每次通过验证的提交和运行。假设某题登记的是黎曼猜想的形式化陈述，贡献者在仍然开放的 PR 中提交证明，模板 CI 针对登记的命题和本次提交签发 `proved` 回执。网站核实回执后立即更新题目，并链接到该提交的证明。随后作者即使关闭 PR，或又推送了一个验证失败的版本，读者仍可查到先前通过的版本。新提交有自己的验证结果。

| 需要核对 | 由谁提供 | 站点的判断 |
| --- | --- | --- |
| 哪道题 | 发布时登记的 repo ID、目标 ID、摘要、受信基线与环境 | 回执必须对应此题发布的命题及有效依赖。 |
| 哪次提交 | 模板回执及其对应的 CI 运行 | 以本次运行实际验证的证明提交 SHA 为准。即使完成通知晚到，结果仍归到该 SHA。 |
| 验证结论 | 题仓受保护基线的标准工作流及原始制品 | 核对运行、验证环境、`plan.json`、`proof-output/receipt.json` 和 `proof-output/kernel.log`。数学回执中证明 P 对应 `proved`，证明 ¬P 对应 `disproved`。普通构建成功、跳过检查或另一命题的回执均不满足条件。门户核验后，App 为符合条件的当前待合并提交签发必需状态。 |
| 贡献来自谁 | 运行关联的 PR、题目仓中的 PR 对象和 GitHub 作者 ID | 将署名关联到该次运行对应的 PR。若作者关联暂缺，先展示已验证的证明，取得身份后补上署名。 |

发布时，门户在已核验的题目仓配置订阅 `workflow_run` 和 `pull_request` 事件的 webhook，向生产站点的 `/api/github/webhook` 投递签名事件。API 对 `action=completed` 校验请求体签名，并按仓库 ID 找到登记的安装与固定目标。事件如果带有安装 ID，也须与登记一致。API 持久保存运行及尝试编号，供回执处理读取原始运行。PR 开放期间即可处理。漏收事件可按运行标识重放同一处理流程。[GitHub webhook 事件](https://docs.github.com/en/webhooks/webhook-events-and-payloads) · [验证 webhook 签名](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries)

按题目仓 ID、目标摘要和证明提交 SHA 唯一保存已验证的证明，记录可信运行、验证时间及必要回执字段。读者可区分证明 P 与证明 ¬P 的记录，并打开对应的提交和运行。同一提交的重复通知或重跑只计一次。若多个 PR 引用同一份证明，可分别关联 PR，题目页按提交展示一次。账户页按已关联的 GitHub 作者展示贡献。

## 原文要求给出答案时如何验收

Fang–Xia 4.7 请读者算出极值。即使证明每个有限置换集合都有一个最大可行族，读者仍然不知道最大有多大。Crupi–Ficarra 5.3 请读者判定哪些尺寸可实现。写出“可实现的尺寸构成一个集合”同样没有提供判据。以下是这两类题的产品契约，交付状态由路线图中的题号、审核和 CI 记录确定。[Fang–Xia §4.3](https://arxiv.org/pdf/2506.00360v3#page=13) · [Crupi–Ficarra §5](https://arxiv.org/pdf/2507.05037v2#page=13) · [交付路线图](https://github.com/the-omega-institute/lean4human/issues/660#issuecomment-7636381623)

| 步骤 | 写者和权威输入 | 验收结果 |
| --- | --- | --- |
| 编号与冻结 | 发布者在门户提交原文版本与位置、完整参数范围、双语题面及 Lean 文件。文件声明答案类型 `wishpool_answer_type` 和接收该类型的正确性谓词 `wishpool_answer_spec`。 | 门户验证文件、分配题号，向题仓写入原字节，并将原稿提交和目标摘要绑定到该号。同一发布请求的重放回到原号。 |
| 来源审核 | 独立审核者逐项比对原文、固定原稿、目标文件及证明义务。 | 审核者指出哪些参数由原文给定、哪个量由解题者给出，以及怎样的表达算回答了原问。目标修订后按新提交和摘要重新核对。 |
| 解答 | 解题者在题仓给出可计算的 `wishpool_answer` 和定理 `wishpool_solution : wishpool_answer_spec wishpool_answer`。 | 固定版 Mathesis 对受信目标与这份解答核验。只有存在性定理、缺少一侧蕴含，或证明适用于另一个答案时，无法取得该答案的成功回执。 |
| 读回与恢复 | 门户从题仓的固定运行、尝试编号和解答提交读取验证结果。 | 读者从永久题号进入被验证的那版答案。晚到、重复或失败的运行沿用现有回执处理和恢复入口。 |

**精确极值。** Fang–Xia 的对象是同一族中任意不同的两个置换。原文按两者在相同位置的相同取值数定义交数。答案应让读者取得给定阶数的最大值和达到它的族。正确性分别说明该族满足禁交条件、其大小等于所报数、每个可行族的大小都不超过这个数。只验证某个阶数时，在题面、目标和回执中指向该阶数的样例。[原文问题 4.7](https://arxiv.org/pdf/2506.00360v3#page=13)

**分类判据。** Crupi–Ficarra 的范围是素数幂 `q > 5`、经典平面 `PG(2,q)` 和 `2q+2 ≤ k ≤ 3q−5`。答案应让读者用给定的 `q,k` 作判定，并证明在此范围中，判据为真当且仅当存在大小为 `k` 的阻塞半卵形。独立审核同时核对割线、切线及阻塞条件，识别把原存在问题换名后交还读者的表述。论文第 2 页另问真实最小尺寸，区间下端只标示本问检验的起点。对群或复杂度分类，按各自原文冻结分类对象及分类结论所需的证明。[原文问题 5.3](https://arxiv.org/pdf/2507.05037v2#page=13) · [最小尺寸的提问](https://arxiv.org/pdf/2507.05037v2#page=2)

**分发与回退。** Mathesis 负责声明与内核检查，模板负责将固定修订及工作流交给新题仓，门户按修订和工作流摘要认领结果。先在 Mathesis 验收原有命题证明、否证和新答案的正反例，再把具体修订纳入门户的受信集合。staging 用该候选验证之后，先部署能读取新旧工作流的门户，同时维持原发布输入契约。随后升级生产建仓共用的模板，核对生成结果，最后开放答案型目标输入。这使发布者在任一步骤都只会拿到支持该目标的题仓。切换失败时暂停新格式发布，保留已分配的题号、目标摘要和原运行。可将新仓的模板恢复到上一个已验收版本，已生成的题仓仍以各自固定的版本恢复。[门户采用](https://github.com/the-omega-institute/lean4human/issues/988) · [上游验证器](https://github.com/the-omega-institute/mathesis/issues/301)

**状态与成本。** 每个题号继续使用一个冻结目标，每次解答引用一个提交。Git 保存原字节和历史，门户现有 MongoDB 记录保存发布和回执状态。正式判定需要与提交对应的内核验证，访问题页只需读已有结果。部署锁定的 chrono-kameo-es v0.5.1 中，具名订单展示确认与恢复，三节点和榜单演练展示重投与重建。赛事、在线通知和压测分别涉及高频计数、临时状态与吞吐测量。本次写入与现有题仓发布和回执路径一致，新增的计算在题仓 CI，具体耗时以原运行计。[数据与恢复](architecture.zh.md#business-design) · [锁定版集群示例](https://github.com/ChronoAIProject/chrono-kameo-es/blob/3aff54898c949289df2624ac531b21a242eb3276/examples/order_cluster.rs)

## 本仓的最小实施面

| 数据或入口 | 首版设计 | 使用方 |
| --- | --- | --- |
| 题目与发布进度 | MongoDB 保存草稿及版本、题号、发布阶段、仓库与目标基线的映射。题号、已绑定的 repo ID 各自唯一。 | 后台发布/恢复、公共题库和详情。 |
| 账号绑定、证明记录 | 保存账号映射、固定目标下通过的提交及其 CI 回执、关联 PR 和作者。Webhook 接收记录同时承载处理状态，处理成功且超出重送窗口后可清理。未解决的失败保留至恢复。 | 题目状态、账户页、证明署名、重送与恢复。 |
| 公共 API | 建议 `GET /api/v1/problems` 支持编号、标题、状态和分页。`GET /api/v1/problems/{identifier}` 返回目标、仓库和已验证的证明。 | 匿名访客与前端。 |
| 发布 API | 在 `/api/v1/admin/problems` 下创建及修订草稿，针对固定草稿版本发起发布、读取进度、恢复失败步骤。所有写入复用现有会话、来源及角色检查。 | 管理员。 |
| 账号与事件 API | 在现有账户页增加 GitHub 绑定、回调、解绑和我的贡献。`POST /api/github/webhook` 接收逐仓签名事件。 | GitHub 用户授权、题目仓、参与者。 |

建仓使用安装令牌的 `Repository creation: write` 和 `Contents: read`。配置逐仓 webhook 时另签只限该仓且授予 `Webhooks: write` 的安装令牌。初始化需要目标仓内容写权限。读取 PR、工作流或检查用各自的读权限。App 用 `Administration: write` 配置题仓规则，用 `Commit statuses: write` 签发合入状态，用 `Contents: write` 合并已通过的 PR。关闭不符合作者条件的 PR 时，仅为该题仓申请 `Pull requests: write` 令牌。App 按操作收窄签发的令牌。用户绑定只走现有 App 的用户授权流程。题目仓的证明作业使用工作流自己的权限。[GitHub App 权限表](https://docs.github.com/en/rest/authentication/permissions-required-for-github-apps)

## 实施顺序与验收

| 交付批次 | 可并行的工作和依赖 | 看得见的验收结果 |
| --- | --- | --- |
| 1 · 题库与发布表单 | 本仓接入 SPEC、数据约束、权限、题库/详情和发布状态。与模板的工作区、目标和 CI 开发并行。 | 匿名可读已发布题。普通成员调用发布 API 被拒绝。管理员能保存并预览草稿，草稿不会出现在公共列表。 |
| 2 · 一键生成可解题仓 | 对接模板初始化输入/输出，使用已启用的模板和现有 GitHub App 安装进行真实建仓验收。 | 管理员点击发布得到一个题号、一个公开仓库。访客从题库进入，能定位同一条 Lean 命题和可编辑的证明入口。双击发布、创建后中断再恢复均指向同一仓。 |
| 3 · 绑定 GitHub | 复用现有 App OAuth，在生产回调上验收绑定及解绑。 | 两个站内账户无法同时绑定同一 GitHub ID。用户改名后仍能匹配。未绑定的参与者仍可 fork 和发 PR。 |
| 4 · CI 自动判定成立或不成立并署名 | 题库按可信回执展示「已证明」或「已否证」。用真实 fork PR 核对命题、证明方向、提交与作者。 | 外部用户提交正确证明，PR 仍开放时题目即显示「已证明」。后来提交失败版本并关闭 PR，题目仍链接到原成功提交。延迟或重送同一回执，署名只出现一次。用户事后绑定也能看到贡献。另一道待证题只收到通用构建成功或改题后自证的结果时，仍显示「待证明」。 |

### 试点已验证的结果

管理员从正式站发布 Detlefs 命题，模板生成同名题仓（GitHub ID `1481179315`）。重送发布请求后仍指向原仓。准入 CI 发布固定命题及基线凭据后，访客可以匿名打开题页、Lean 原文和证明入口。[固定命题及准入凭据](https://github.com/lean4human/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/releases/tag/paper-elaboration-b8acb914bb481f01aabc507b6beff038859cc00b)

迁移前，维护者从自己的 fork 提交证明，PR 开放期间正式站已显示「已证明」。首次成功运行经管理员重放登记。同一 PR 后续提交了错误余数，CI 验证失败，原成功记录仍可查。恢复正确解答后，门户自动登记新提交 `703b4c28` 和 PR 作者 `loning`。两次成功提交各有独立凭据。旧组织规则和镜像同步已停用，历史回执沿用原运行链接。[试点 PR](https://github.com/lean4human/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/pull/2) · [自动登记的 CI 运行](https://github.com/lean4human/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/actions/runs/46966300377) · [迁移验收 #64](https://github.com/the-omega-institute/lean4human/issues/64#issuecomment-7361898511)

正式站部署 `25b5040` 后，Detlefs PR #6 的解答和 Lean 辅助文件通过标准工作流。门户自动登记运行 `46991829514` 的 `proved` 回执，公开历史也保留旧记录。现行规则要求 App 状态，修改命题或工作流的 PR 被阻止合入。 [门户 PR #66](https://github.com/the-omega-institute/lean4human/pull/66) · [生产部署](https://github.com/the-omega-institute/lean4human/actions/runs/46989710025) · [证明 PR #6](https://github.com/lean4human/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/pull/6) · [原始运行](https://github.com/lean4human/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/actions/runs/46991829514/attempts/1) · [门户公开历史](https://lean4human.org/api/v1/problems/L4H-20261202-190604-F2F4-DetlefsFourResidueCharacterizationHasACounterexample/proofs)

管理员发布页的两个复制按钮已用隔离 Chrome 验收。用正式站网页和管理员 API 的只读响应回放页面，剪贴板分别得到与 GitHub 仓名逐字一致的题号和可匿名打开的 HTTPS 永久链接。[编号与链接 #48](https://github.com/the-omega-institute/lean4human/issues/48)

门户已合入凭据延迟时自动重试的修复。测试覆盖首次读到可信来源时制品尚未发布、之后同一 CI 再次运行，以及服务重启后凭本地归档恢复原提交。33 项 API 单测和 40 项数据库集成测试通过。[修复 PR #61](https://github.com/the-omega-institute/lean4human/pull/61) · [运行结果](https://github.com/the-omega-institute/lean4human/actions/runs/46974922559)

### 首版剩余验收

| 使用方 | 可观察的完成条件 | 跟踪 |
| --- | --- | --- |
| 读者 | 在题库、详情和 API 查到同一份证明固定命题 P 的否定 ¬P 的可信回执及「已否证」结论。 | [两种终态 #47](https://github.com/the-omega-institute/lean4human/issues/47) |
| 外部贡献者 | 从自己的 fork 提交解答，通过 CI 后再绑定 GitHub，在个人页查到该 PR 和成功提交。 | [完整验收 #11](https://github.com/the-omega-institute/lean4human/issues/11) |
| 不同学科的管理员 | 模板 #21 修复并由正式模板采用后，发布已有的归并排序长度与折返运动草稿。在公开题库和 GitHub 按永久题号找到两题，分别核对正证 `proved` 和否证 `disproved` 的独立 CI 回执已入账。 | [学科与检索 #14](https://github.com/the-omega-institute/lean4human/issues/14) · [模板文件检查 #21](https://github.com/the-omega-institute/lean4human-prover-template/issues/21) |
| 模板维护者 | 首次收到解答文件时，题仓的文件检查能识别允许的路径。 | [模板文件检查 #21](https://github.com/the-omega-institute/lean4human-prover-template/issues/21) |

各项的最新进度和原始验收证据维护在同一份[首版路线图](https://github.com/the-omega-institute/lean4human/issues/4)。

默认分支 `dev` 持续部署到 NyxID 的 `lean4human/apps/lean4human`。GitHub 账户绑定使用该站的 `/api/auth/github/callback`，六个题仓的证明事件投递到该站的 `/api/github/webhook`。[生产门户](https://lean4human.org/zh/problems) · [生产部署记录](https://github.com/the-omega-institute/lean4human/actions/runs/47367865882/job/145283033424)
