import type { GraphKind } from './knowledgeEdges.ts'
import type { Locale } from './locale.ts'

export type AssayVerdictMode = 'proved' | 'disproved' | 'rejected'
export type LogicEdgeKind = GraphKind
export type LogicDomainKey =
  | 'mathematics'
  | 'algorithms-complexity'
  | 'distributed-systems'
  | 'cryptography-security'
  | 'game-theory-mechanism'

type Point = Readonly<{ x: number; y: number }>
type NodeId = 'work' | LogicEdgeKind

export const logicSpectrumViewBox = { width: 360, height: 220 } as const

const nodePositions = {
  work: { x: 76, y: 110 },
  create: { x: 195, y: 43 },
  local: { x: 242, y: 108 },
  external: { x: 190, y: 174 },
  derived: { x: 306, y: 47 },
} as const satisfies Record<NodeId, Point>

const directedEdges: readonly Readonly<{
  kind: LogicEdgeKind
  from: NodeId
  to: NodeId
  control: Point
}>[] = [
  { kind: 'create', from: 'work', to: 'create', control: { x: 120, y: 44 } },
  { kind: 'local', from: 'work', to: 'local', control: { x: 160, y: 128 } },
  { kind: 'external', from: 'work', to: 'external', control: { x: 117, y: 175 } },
  { kind: 'derived', from: 'create', to: 'derived', control: { x: 249, y: 20 } },
]

type NodeLabels = Readonly<Record<NodeId, string>>

export function layoutLogicSpectrum(labels: NodeLabels) {
  const ids: readonly NodeId[] = ['work', 'create', 'local', 'external', 'derived']
  const nodes = ids.map(id => ({ id, label: labels[id], ...nodePositions[id] }))
  const edges = directedEdges.map(({ kind, from, to, control }) => {
    const start = nodePositions[from]
    const end = nodePositions[to]
    return {
      kind, from, to, start: { ...start }, control: { ...control }, end: { ...end },
      path: `M ${start.x} ${start.y} Q ${control.x} ${control.y} ${end.x} ${end.y}`,
    }
  })
  return { viewBox: { ...logicSpectrumViewBox }, nodes, edges }
}

type LeanExample = Readonly<{ targetLean: string; proofLean: string }>
type DomainCopy = Readonly<{
  title: string
  sourceKind: string
  informalClaim: string
  blindSpot: string
  proved: string
  disproved: string
  nodeLabels: NodeLabels
}>
type Specimen = Readonly<{
  proved: LeanExample
  disproved: LeanExample
  en: DomainCopy
  zh: DomainCopy
}>

// Each verdict shows a frozen variant of the claim. The rejected submission reuses
// the proved target byte for byte while leaving its proof unfinished.
const specimens = {
  mathematics: {
    proved: {
      targetLean: 'def Target : Prop := ∀ n : Nat, (n + n) % 2 = 0',
      proofLean: 'theorem assay : Target := by\n  intro n\n  omega',
    },
    disproved: {
      targetLean: 'def Target : Prop := ∀ n : Nat, (n + n + 1) % 2 = 0',
      proofLean: 'theorem assay : ¬ Target := by\n  intro h\n  exact (by decide : (0 + 0 + 1 : Nat) % 2 ≠ 0) (h 0)',
    },
    en: {
      title: 'Mathematics',
      sourceKind: 'Textbook lemma',
      informalClaim: 'Adding two copies of the same natural number gives an even number.',
      blindSpot: 'An offset of one changes the parity. The statement must fix exactly which terms are added.',
      proved: 'Lean proved that the sum leaves remainder 0 for every natural number.',
      disproved: 'Lean proved the negation of the offset variant. At n = 0 the sum is 1, with remainder 1.',
      nodeLabels: { work: 'Parity lemma', create: 'Even double', local: 'Remainder', external: 'Division lemma', derived: 'Odd successor' },
    },
    zh: {
      title: '数学',
      sourceKind: '教材引理',
      informalClaim: '把同一个自然数加两次，得到偶数。',
      blindSpot: '多加 1 就会改变奇偶性。命题需要写清实际相加的项。',
      proved: 'Lean 已证明，对每个自然数，两倍数除以 2 的余数都是 0。',
      disproved: 'Lean 已证明加 1 版本的否定。取 n = 0，和为 1，余数为 1。',
      nodeLabels: { work: '奇偶性引理', create: '偶数倍和', local: '余数', external: '除法引理', derived: '奇数后继' },
    },
  },
  'algorithms-complexity': {
    proved: {
      targetLean: 'def candidate (left right : Nat) : Nat := min left right\n\ndef Target : Prop :=\n  ∀ left right : Nat, candidate left right ≤ left ∧ candidate left right ≤ right',
      proofLean: 'theorem assay : Target := by\n  intro left right\n  exact ⟨Nat.min_le_left left right, Nat.min_le_right left right⟩',
    },
    disproved: {
      targetLean: 'def candidate (left _right : Nat) : Nat := left\n\ndef Target : Prop :=\n  ∀ left right : Nat, candidate left right ≤ left ∧ candidate left right ≤ right',
      proofLean: 'theorem assay : ¬ Target := by\n  intro h\n  exact (by decide : ¬ candidate 2 1 ≤ 1) (h 2 1).2',
    },
    en: {
      title: 'Algorithms & Program Specs',
      sourceKind: 'Program specification',
      informalClaim: 'The routine returns a value no greater than either input.',
      blindSpot: 'Examples with the smaller input first can miss an implementation that always returns the first input.',
      proved: 'Lean proved both bounds for the implementation that returns the minimum.',
      disproved: 'Lean proved the negation for the first-input implementation. On inputs 2 and 1 it returns 2, above 1.',
      nodeLabels: { work: 'Minimum spec', create: 'Both bounds', local: 'Input order', external: 'Minimum lemma', derived: 'First-input bound' },
    },
    zh: {
      title: '算法与程序规约',
      sourceKind: '程序规约',
      informalClaim: '程序返回的值不大于任何一个输入。',
      blindSpot: '若样例总把较小值放在前面，固定返回首个输入的实现也能通过样例。',
      proved: 'Lean 已证明，返回最小值的实现满足两个上界。',
      disproved: 'Lean 已证明固定返回首个输入的实现违反规约。输入 2 和 1 时返回 2，大于 1。',
      nodeLabels: { work: '最小值规约', create: '两个上界', local: '输入次序', external: '最小值引理', derived: '首输入上界' },
    },
  },
  'distributed-systems': {
    proved: {
      targetLean: `abbrev Overlap (a b c d : Fin 3) : Prop :=
  ∃ voter : Fin 3, (voter = a ∨ voter = b) ∧ (voter = c ∨ voter = d)

def Target : Prop :=
  ∀ (a b c d : Fin 3), a ≠ b → c ≠ d → Overlap a b c d`,
      proofLean: 'theorem assay : Target := by\n  unfold Target\n  decide',
    },
    disproved: {
      targetLean: `abbrev Overlap (a b c d : Fin 4) : Prop :=
  ∃ voter : Fin 4, (voter = a ∨ voter = b) ∧ (voter = c ∨ voter = d)

def Target : Prop :=
  ∀ (a b c d : Fin 4), a ≠ b → c ≠ d → Overlap a b c d`,
      proofLean: 'theorem assay : ¬ Target := by\n  intro h\n  exact (by decide : ¬ Overlap 0 1 2 3) (h 0 1 2 3 (by decide) (by decide))',
    },
    en: {
      title: 'Distributed Consensus Protocols',
      sourceKind: 'Protocol specification',
      informalClaim: 'Any two groups that can approve a decision share at least one voter.',
      blindSpot: 'The guarantee depends on both the voting threshold and the size of the electorate.',
      proved: 'Lean checked all pairs of distinct voters in a three-voter system and proved every pair of groups overlaps.',
      disproved: 'With four voters, Lean verified that the groups {0, 1} and {2, 3} have no voter in common.',
      nodeLabels: { work: 'Quorum rule', create: 'Shared voter', local: 'Voter count', external: 'Set intersection', derived: 'Overlapping approvals' },
    },
    zh: {
      title: '分布式共识协议',
      sourceKind: '协议规约',
      informalClaim: '任意两组有权批准决议的投票者至少有一名共同成员。',
      blindSpot: '这项保证同时取决于批准门槛和投票者总数。',
      proved: 'Lean 已检查三投票者系统中的全部二人小组，证明任意两组都有交集。',
      disproved: '共有四名投票者时，Lean 验证了小组 {0, 1} 与 {2, 3} 没有共同成员。',
      nodeLabels: { work: '法定人数规则', create: '共同投票者', local: '投票者人数', external: '集合交集', derived: '批准小组相交' },
    },
  },
  'cryptography-security': {
    proved: {
      targetLean: `def maskBit (bit mask : Bool) : Bool := bit != mask

def Target : Prop :=
  ∀ bit mask : Bool, maskBit (maskBit bit mask) mask = bit`,
      proofLean: 'theorem assay : Target := by\n  unfold Target\n  decide',
    },
    disproved: {
      targetLean: `def maskBit (bit mask : Bool) : Bool := bit != mask

def Target : Prop :=
  ∀ bit first second : Bool, maskBit (maskBit bit first) second = bit`,
      proofLean: 'theorem assay : ¬ Target := by\n  intro h\n  exact (by decide : maskBit (maskBit false true) false ≠ false) (h false true false)',
    },
    en: {
      title: 'Cryptography & Security Reductions',
      sourceKind: 'Cryptographic specification',
      informalClaim: 'Applying the same XOR mask a second time recovers the original bit.',
      blindSpot: 'Recovery requires matching masks. The claim covers recovery of one bit and makes no claim about secrecy.',
      proved: 'Lean checked every bit and mask combination and proved exact recovery with the same mask.',
      disproved: 'With input 0 and masks 1 then 0, the output is 1. Lean verified this counterexample.',
      nodeLabels: { work: 'Bit masking', create: 'Bit recovery', local: 'Matching masks', external: 'XOR identities', derived: 'Two-step recovery' },
    },
    zh: {
      title: '密码学与安全归约',
      sourceKind: '密码算法规约',
      informalClaim: '对一个比特再应用一次相同的异或掩码，可以恢复原值。',
      blindSpot: '恢复取决于两次掩码一致。命题只保证单个比特的恢复。',
      proved: 'Lean 已检查比特和掩码的全部组合，证明同一掩码能准确恢复原值。',
      disproved: '输入为 0，先用掩码 1，再用掩码 0，输出是 1。Lean 已验证这个反例。',
      nodeLabels: { work: '比特掩码', create: '比特恢复', local: '掩码一致', external: '异或恒等式', derived: '两步恢复' },
    },
  },
  'game-theory-mechanism': {
    proved: {
      targetLean: `def utility (value bid other : Int) : Int :=
  if other ≤ bid then value - other else 0

def Target : Prop :=
  ∀ value bid other : Int, utility value bid other ≤ utility value value other`,
      proofLean: 'theorem assay : Target := by\n  intro value bid other\n  unfold utility\n  split <;> split <;> omega',
    },
    disproved: {
      targetLean: `def utility (value bid other : Int) : Int :=
  if other ≤ bid then value - bid else 0

def Target : Prop :=
  ∀ value bid other : Int, utility value bid other ≤ utility value value other`,
      proofLean: 'theorem assay : ¬ Target := by\n  intro h\n  exact (by decide : ¬ utility 5 4 3 ≤ utility 5 5 3) (h 5 4 3)',
    },
    en: {
      title: 'Game Mechanisms & Scientific Axioms',
      sourceKind: 'Auction rule',
      informalClaim: 'Bidding your true value gives at least as much payoff as any other bid in this auction.',
      blindSpot: 'The claim depends on how the winner pays and how ties are resolved. Here a tie wins and a loss pays zero.',
      proved: 'Lean proved the payoff bound when the winner pays the other bid.',
      disproved: 'When the winner pays their own bid, with value 5 and opposing bid 3, bidding 4 pays off 1 while bidding 5 pays off 0. Lean verified the counterexample.',
      nodeLabels: { work: 'Auction rule', create: 'Truthful bid', local: 'Tie rule', external: 'Utility order', derived: 'No gain from deviation' },
    },
    zh: {
      title: '博弈机制与科学公理',
      sourceKind: '拍卖规则',
      informalClaim: '在这种拍卖中，按真实估值出价的收益至少与其他出价一样高。',
      blindSpot: '结论取决于赢家怎么付款、平局怎么判。这里平局算赢，落败收益为 0。',
      proved: '赢家按对手出价付款时，Lean 已证明其他出价的收益至多等于如实出价的收益。',
      disproved: '赢家按自己出价付款时，估值为 5，对手出价为 3。出价 4 的收益为 1，如实出价的收益为 0。Lean 已验证这个反例。',
      nodeLabels: { work: '拍卖规则', create: '如实出价', local: '平局规则', external: '收益比较', derived: '偏离无收益' },
    },
  },
} satisfies Record<LogicDomainKey, Specimen>

const domainKeys = Object.keys(specimens) as LogicDomainKey[]

export type LogicAssayReceipt = LeanExample & Readonly<{ verdict: AssayVerdictMode; receipt: string }>
export type LogicSpectrumDomain = Pick<DomainCopy, 'title' | 'sourceKind' | 'informalClaim' | 'blindSpot'> & Readonly<{
  key: LogicDomainKey
  subjectKey: LogicDomainKey
  assays: Readonly<Record<AssayVerdictMode, LogicAssayReceipt>>
  graph: ReturnType<typeof layoutLogicSpectrum>
}>

function localizedDomain(key: LogicDomainKey, language: 'en' | 'zh'): LogicSpectrumDomain {
  const { proved, disproved, [language]: copy } = specimens[key]
  return {
    key,
    subjectKey: key,
    title: copy.title,
    sourceKind: copy.sourceKind,
    informalClaim: copy.informalClaim,
    blindSpot: copy.blindSpot,
    assays: {
      proved: { ...proved, verdict: 'proved', receipt: copy.proved },
      disproved: { ...disproved, verdict: 'disproved', receipt: copy.disproved },
      rejected: {
        verdict: 'rejected',
        targetLean: proved.targetLean,
        proofLean: 'theorem assay : Target := by\n  sorry',
        receipt: language === 'zh'
          ? '证明仍依赖 Lean 的 sorryAx 公理，验收拒绝。冻结的 Target.lean 保持原样，命题尚未由此次提交判定。'
          : 'The assay rejected the proof because it depends on Lean’s sorryAx axiom. The frozen Target.lean remains intact and this submission has no verdict on the claim.',
      },
    },
    graph: layoutLogicSpectrum(copy.nodeLabels),
  }
}

export function getLogicSpectrumDomains(locale: Locale): readonly LogicSpectrumDomain[] {
  const language = locale === 'zh' ? 'zh' : 'en'
  return domainKeys.map(key => localizedDomain(key, language))
}

export function nextDomainIndex(current: number, key: string, total: number): number | null {
  if (total <= 0) return null
  switch (key) {
    case 'ArrowRight': return (current + 1) % total
    case 'ArrowLeft': return (current + total - 1) % total
    case 'Home': return 0
    case 'End': return total - 1
    default: return null
  }
}
