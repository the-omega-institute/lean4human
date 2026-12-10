# 论文核验盲评 · 2026-12-10

维护者要判断给定的论文摘录能否支持候选记录。两次独立模型调用各读同一份英文题面，各找对 4/4 个错误，接受 4/4 条忠实记录。八条记录来自四篇论文，各篇贡献一错一对。本轮用于验证局部复核和离线复判，正式派单仍按现行资格规则执行。[调用前登记的题面、答案与评分器摘要](https://github.com/the-omega-institute/lean4human/issues/701#issuecomment-7584205008)

## 固定输入与判法

| 题号 | 原文位置与任务 | 原版 PDF 的 SHA-256 |
| --- | --- | --- |
| Q01–02 | 注意力缩放、解码器自注意力掩码。[Attention Is All You Need，v7，式 1 与 §3.2.3](https://arxiv.org/pdf/1706.03762v7) | `bdfaa68d8984f0dc02beaca527b76f207d99b666d31d1da728ee0728182df697` |
| Q03–04 | 第二原点矩偏差校正、稳定项位置。[Adam，v9，算法 1](https://arxiv.org/pdf/1412.6980v9) | `eab9c73ae2ceda884b94830bda99312254bac4806f6c9f045cbab90721ecda31` |
| Q05–06 | 训练批次方差、推断用总体方差估计。[Batch Normalization，v3，算法 1、2](https://arxiv.org/pdf/1502.03167v3) | `bdc69e0b568f41d8d3181cc9077a461f58fcdd1c70c9f49efe60a05ee6109655` |
| Q07–08 | 单样本同一时间步内中心化、负倍缩放。[Layer Normalization，v1，§§3–3.1](https://arxiv.org/pdf/1607.06450v1) | `c464f839fb8d59f7fde92f9b4caa67c2d1f2f196b88f93fb60502249df0aaef7` |

参测者读到的材料包括原文的局部转述、候选记录和四种复核决定。每题选一项并写一个能核对的公式、数值或原文条件。组织者在调用前固定各题正确选项、表示接受的选项和理由。模型只收到题面和系统指令。评分器对题面校验 SHA-256，按题号匹配，允许答案乱序。对于错误记录，它区分找到准确错处、发现问题但理由选错和漏判。对于忠实记录，它区分正确接受和误报。依据文本由复核者逐题阅读。[题面](prompt.txt) · [答案与判据](key.json) · [评分器](score.py)

## 重放提交的结果

在本仓根目录运行以下命令。只需 Python 3 标准库。输出含每题所选项、预期项、类别、原回答依据和参考理由。

```sh
python3 -B experiments/paper-review/score.py
```

两份结果均来自 Claude Code 2.1.339 的单轮调用，环境为 macOS 26.6.2 arm64。型号取自 CLI 的 `modelUsage`，并保留实际请求别名。每个回执保存最终回答文本、其 UTF-8 摘要、提取的八个答案、退出码、停止原因、UTC 起止时间和 CLI 计量。第一份回答带单个 Markdown JSON 围栏，提取时只去掉该围栏。两次调用退出码均为 0，标准错误为空。[原始作答与计量](results.json)

| 回执型号 | 定位错因 | 理由选错 | 漏判 | 正确接受 | 误报 | CLI 耗时 | CLI 标价估算 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| claude-sonnet-5-5 | 4/4 | 0/4 | 0/4 | 4/4 | 0/4 | 10.181 秒 | US$0.02214 |
| claude-haiku-5-5 | 4/4 | 0/4 | 0/4 | 4/4 | 0/4 | 9.661 秒 | US$0.0014698 |

逐题复核时，两份答案都在 Q01 给出缩放后的对数优势 2，在 Q04 指出 epsilon 与平方根的顺序，在 Q06 得出校正值 12，在 Q08 给出标准差乘 2 而分子乘 −2。四条正确记录的依据分别覆盖当前位置可见、首步偏差校正、训练批次除以 2，以及各时刻的共同平移被中心化抵消。

运行失败的回执保留型号、失败状态和错误。失败单列；缺题、重复题号、非法选项或空依据使整份回执无效。输入绑定失败时，评分器退出 1。完整回放含有效记录和显式运行失败时退出 0，读取各份回执的状态才能确定参与和计分人数。针对这些边界的七项测试使用合成输入。[评分测试](test_score.py)

## 再次调用模型

如需研究同一份公开题面的新回答，在有权调用模型的 Claude Code 环境下，从本仓根目录运行。每个别名使用独立空目录，系统指令、标准输入和 CLI 选项与首次调用相同。服务端模型别名、默认采样和可用版本会变化，故新回答应标记成新运行。此命令写到新的临时目录，输出路径见终端。

```sh
trial_prompt="$PWD/experiments/paper-review/prompt.txt"
trial_dir=$(mktemp -d)
for model in sonnet haiku; do
  mkdir "$trial_dir/$model" || exit 1
  (cd "$trial_dir/$model" && claude -p --model "$model" --tools '' \
    --strict-mcp-config --mcp-config '{"mcpServers":{}}' --setting-sources '' \
    --disable-slash-commands --no-session-persistence \
    --system-prompt 'Use only the supplied paper-review exercise. Return the requested final JSON.' \
    --output-format json < "$trial_prompt") > "$trial_dir/$model.json" 2> "$trial_dir/$model.stderr"
  echo "$?" > "$trial_dir/$model.exit"
done
echo "$trial_dir"
```

## 成绩的用途与边界

这两次调用来自同一供应商，每个型号仅跑一次。题目共享论文、摘要给出了所需依据，四选一缩小了检索范围，正确选项位置还呈周期重复。两个型号均达到本组上限。这批回执无法估计真实全文中的严重漏判率、独立评审之间的分歧或设线后的误挡率。公开后的题面供练习与回放使用。后续受控盲评须另选未公开的论文组，覆盖附录遗漏、量词或假设变化、外部解答复用和等价 Lean 陈述，并按完整观察期记录结果。[现行试点与资格策略](../../docs/PRD-community-honors.zh.md)

由 Agent 参与的证明 PR 沿用题仓既有 chrono-harness 工作事件记录工具和已确认的实际模型，在事件前简述各自分工。任一模型无法确认时停止参与和提交。[贡献说明](../../docs/PRD-agent-disclosure.zh.md) 同一作者可换用不同工具。证明核验、首证归属和论文积分各有独立的生产回执。此实验由宿主维护，评分器仅从本目录读取题面、答案和结果并写标准输出。其运行不需要本站账号、数据库、模型凭据或网络。仓库保留本轮八题与两份脱敏最终回执用于复算；新的练习运行保存在操作者临时目录。[技能仓职责](https://github.com/the-omega-institute/lean4human-agent-skills/issues/38) · [题仓模板职责](https://github.com/the-omega-institute/lean4human-prover-template/issues/114)
