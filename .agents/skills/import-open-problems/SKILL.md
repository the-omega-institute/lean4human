---
name: import-open-problems
description: 从 trureturing 或指定论文批量录入 Lean4Human 开放问题与猜想时使用。按原文逐题定类、查重，发布完整命题，并在管理员题仓 PR 引用已有的形式化结果。
---

# 批量录入开放问题

## 从索引回到原文

从 `the-omega-institute/trureturing` 解析并固定本批使用的完整提交 SHA。读该版本的 `skills/autonomous-research/SKILL.md` 中关于外部问题和 `Problems/` 的约定，从问题档案追到所引论文、原题位置、研究记录及 Lean 声明。批量枚举可用 Git 的子树清单；使用 GitHub API 时取 `Problems` 子树，检查分页和 `truncated`。记录扫描版本、范围、档案数与本批实际核读数。一份档案可能涉及多个问题或子问。只扫描目录时，只报告目录覆盖范围。

逐条打开指定版本的论文，抄录足以识别命题的原句及页码、编号或公式。核对作者、定义域、量词、假设、结论方向及子问的相互关系。区分预印本各版和期刊版。将中英题面及 Lean 的每个实质条件对回原文；原文问“是否 P”时固定 P，允许证明 P 或否证 P。极值题若要求给出具体最小值，目标需刻画该值、给出下界并能达到；仅断言自然数集合有最小元会丢掉原问题。分类或构造题也应逐项对照作者所求。原文或等价 Lean 表述尚未核实时，标出缺口，继续处理其他条目。

有通行名称的题，中英文标题写出该名称的全称。用原论文或明确使用该名称的研究文献核对人名、数学对象和命题范围，并在引文中保留定位。原文只给题号时可用「作者、论文名、题号」加简短题意。只录特例时在标题写明限定条件。查重时一并检索通行名、别名和原题号。已发布题通过 `PATCH /api/v1/admin/problems/{id}/metadata` 在原题号更新双语标题，保留其他展示字段，再从两个语言的公开题页核对。

## 给各项结论找到出处

| 读到的证据 | 在 Lean4Human 的写法 |
| --- | --- |
| 论文标为 Conjecture，或作者实际提出 Question / Problem | 复用 `source`、`form` 标签，分别按出处和原文选 `research-paper`、`conjecture` 或 `open-question`。原文有猜想时可为该处引文标 `original-conjecture`。 |
| 有文献在某日期明确记载问题开放 | 在该处引文标 `open-as-of` 及其有据可查的 `asOf`。只有早期提问、后续情况缺证时，写明原文提问及后续待考。 |
| 原文给出证明、反例，或其定理已直接蕴含答案 | 保留作者对原题的称呼，按书面已知结果登记 `targetRegistration.kind=written-result`。引用相应定理或反例并解释推论步骤，在 `priorCredit` 写原作者及确切范围。书面证明可用 `written-proof`，已知解答可用 `prior-solution`。 |
| 后来文献解决同一完整命题 | 区分提出者、解答者、两个位置和时间。按已有解答登记背景；将后来的归功放到相应引文。 |
| trureturing 有相关论文、Lean 定理、有限计算或特例 | 在引文中注明文献作者、固定版本、实际结论与适用范围。核对与原命题同域、同量词、同方向，或有完整蕴含推导。特例只说明该范围，一般问题保留其有据可查的状态。 |

对尚待解答的题使用 `targetRegistration.kind=open-question`；有完整书面答案则保留“原文已解”或“已有解答”的具体文献依据。两个项目同属一个组织。trureturing 的材料用作引用，成果归属遵循文献；勿写“trureturing 解决了原文问题”，也勿把后出的证明提前算到原论文名下。Lean4Human 的 `proved` / `disproved` 由固定目标的站内验证回执产生。[文献角色与结果展示](../../../docs/architecture-literature-context.zh.md)

## 逐题去重，再发布

1. 比较本批候选、同一任务中已分配的条目以及库内记录。读完 `GET /api/v1/problems?tag.status=all`，将 `nextBefore` 作为下一页的 `before` 并保留筛选参数。用现有授权读完 `GET /api/v1/admin/problems`，将 `nextCursor` 作为下一页的 `before`。检查草稿、建仓中、就绪及撤回记录的详情，必要时打开已有题仓的冻结原稿、`Target.lean`、待合入和已合入 PR。公开列表的默认筛选只含待验证题。
2. 用 DOI 或带版本 arXiv ID、原题号/页码、作者和标题别名找候选，再比对定义、量词、假设和结论。翻译、改题名或等价改写复用同一题号；同一论文的不同子问、一般题与特例分别比对。已有同题草稿时，打开原 ID 核实缺项，用 `PUT /api/v1/admin/problems/{id}` 提交当前 revision 和补齐的完整 content，用返回的新 revision 发布。已编号的条目沿原记录继续。遇到已撤回的同题，查明原记录及撤回依据，在本批标注跳过。无法判定是否重复时保留两个定位，暂停该条写入。同一命题由一个录入者提交。
3. 发布前准备原作者、精确定位、已有成果归功、中英文题名／题面／价值、假设、Lean 输入及带定位的参考文献。Lean 定义由读者能对照原文的数学对象构成。用现有授权连接和部署的接口提交 JSON。通过 NyxID CLI 写入时显式传 `--header 'Content-Type: application/json'`。完整新题使用 `POST /api/v1/problems/publications`，每个逻辑发布保存一个小写 UUID `Idempotency-Key` 和原请求。同主体、同键、同内容可重放；已有草稿走 `POST /api/v1/admin/problems/{id}/publish` 加保存的 revision。失败读回原 ObjectId、错误和建仓步骤，已编号时按需要在原记录 `recover`。[发布字段与返回值](../../../api/src/publishing-openapi.json) · [连接与发布身份](../../../docs/identity.zh.md)
4. 从 `GET /api/v1/admin/problems/{id}/review` 取冻结原稿坐标。逐项核对论文、原稿与实际 Lean 文件，依据真实发现提交来源审核，跟进题仓维护 PR 及目标准入。读回原题号的 `ready`、题面、标签和引文。未解决的样例到此记录其实际 Lean 状态。

## 用管理员题仓 PR 引用已有解答

对有完整已解证据的题，查题仓是否已有同一目标、同一方向的引用 PR 或回执。有则复用；缺少时，在获准的管理员账号下从题仓当前默认分支开同仓证明 PR。先读该题仓的投稿契约。在允许的解答文件中导入冻结目标及上游模块，按题仓约定用 `-- trureturing-ref: <完整提交 SHA>` 固定上游，调用实际声明证明目标或其否定。PR 正文指明原论文作者、题号、既有书面解答、固定声明链接，以及两者为何对应。只有文字文献时可以引用，尚缺可验证的证明时把该项记为待办。已有书面答案的题同样等待本站回执。[管理员引用 PR 实例](https://github.com/lean4human/L4H-20261206-202132-4942-DDMOGScaledSiteArcMinima/pull/2)

沿题仓登记的检查和合入流程，核对默认分支落地 SHA、实际 `paper-proof` 运行及公开 `GET /api/v1/problems/{problemId}/proofs`。逐题回报原文定位、文献状态、决定（新增、复用或待核实）、草稿 ID 或永久题号，以及已获回执的 PR 和验证方向。以同一批重新查重，核实第二次会复用哪些记录。
