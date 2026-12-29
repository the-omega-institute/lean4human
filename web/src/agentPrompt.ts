import type { Locale } from './locale.ts'
import agreement from '../../api/src/research-agreement.json' with { type: 'json' }

export const researchScopes = ['research', 'proof', 'inventory', 'paper', 'joint', 'identity', 'transfer', 'github', 'zenodo'] as const
export type ResearchScope = typeof researchScopes[number]
export const deliveryOptions = ['draft', 'proof', 'paper', 'joint', 'archive'] as const
export type Delivery = typeof deliveryOptions[number]

export const agentPromptModes = ['research', 'auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]
const agentSkillsRepository = 'https://github.com/the-omega-institute/lean4human-agent-skills'
const cmaResearchUrl = 'https://cma.nyxid.ai/'
const accountSkillSource = 'https://github.com/the-omega-institute/lean4human/blob/dev/.agents/skills/chrono-app-participate/SKILL.md'
export const canonicalSiteOrigin = 'https://lean4human.org'

function siteOrigin(value: string): string {
  if (value.trim() !== value || !/^https?:\/\/[^\s/?#@\\]+\/*$/i.test(value)) return canonicalSiteOrigin
  try {
    return new URL(value).origin
  } catch {
    return canonicalSiteOrigin
  }
}

export function canonicalSiteUrl(path: string, origin = canonicalSiteOrigin): string {
  return new URL(siteOrigin(origin) + '/' + path.replace(/^\/+/, '')).href
}

export type ResearchTask = {
  skill: 'lean4human-auto' | 'lean4human-prove' | 'lean4human-paper-submit' | 'lean4human-paper-review' | 'lean4human-pr-paper'
  goal: AgentPromptMode | 'target' | 'update' | 'submit' | 'revise' | 'comment' | 'review' | 'nomination' | 'writeup'
  argument?: string
  details?: string
  route?: 'direct' | 'github' | 'private' | 'account'
  delivery?: Delivery
  proofOnly?: boolean
  researchScopes?: readonly ResearchScope[]
  site?: string
}

export type SkillTask = ResearchTask | { skill: 'chrono-app-participate'; goal: string }

function directMandate(delivery: Delivery | undefined, copy: Record<string, string>) {
  switch (delivery) {
    case 'proof': return [copy.directProof, copy.agentProofOnly]
    case 'paper': return [copy.directProof, copy.directPaper, copy.directSolo]
    case 'joint': return [copy.directProof, copy.directPaper, copy.directJoint, copy.directNoDeposit]
    case 'archive': return [copy.directProof, copy.directPaper, copy.directJoint, copy.directArchive]
    default: return [copy.directDraft]
  }
}

function researchGoal(task: ResearchTask, copy: Record<string, string>) {
  const goal = copy['agentGoal_' + task.goal]
  const research = task.skill === 'lean4human-auto' && task.goal === 'research'
  const solve = task.skill === 'lean4human-prove' || task.skill === 'lean4human-pr-paper'
  if (!research && !solve) return goal
  const link = canonicalSiteUrl(copy.agentAgreementPath, task.site)
  if (task.route === 'private') return [copy.agentGoal_private, copy.agentPrivate, link].join(' ')
  if (research && task.route === 'direct' && task.researchScopes === undefined) {
    return [goal, ...directMandate(task.delivery, copy), link].join('\n')
  }
  const proofOnly = task.proofOnly || task.goal === 'formalize' || task.goal === 'update'
  // A signed task, including one with no current permissions, cannot fall back to a public pass.
  if (task.route === 'github' && task.researchScopes === undefined) {
    return [research ? copy.agentGoal_github : goal, copy.agentGithub,
      proofOnly ? copy.agentProofOnly : copy.agentGithubPaper,
      !proofOnly && task.goal !== 'writeup' && copy.agentIndependentLean, link].filter(Boolean).join(' ')
  }
  if (!research) return task.route === 'account'
    ? [goal, copy.agentAccountTask, proofOnly && copy.agentProofOnly, link].filter(Boolean).join(' ') : goal
  const scopes = researchScopes.filter(item => task.researchScopes?.includes(item))
  const terms = agreement[copy.agentAgreementPath.startsWith('/zh/') ? 'zh' : 'en']
  const limits = scopes.includes('research')
    ? copy.agentStanding.replace('{scopes}', () => scopes.map(item => terms[item]).join(' · ')) : copy.agentPrivate
  return [goal, limits, copy.agentReview, link].join(' ')
}

export function buildGoalPrompt(task: SkillTask, copy: Record<string, string>) {
  const account = task.skill === 'chrono-app-participate'
  const source = account ? accountSkillSource : agentSkillsRepository
  const skill = !account && task.argument
    ? task.skill + (task.goal === 'nomination' ? ' ' + task.argument : ' (' + task.argument + ')')
    : task.skill
  const goal = account ? task.goal : researchGoal(task, copy)
  const header = copy.agentGoal.replace('{skill}', () => skill).replace('{goal}', () => goal)
  const updates = account ? copy.agentAccountUpdates : copy.agentUpdates
  const text = ['/goal ' + header, !account && task.details, updates, source].filter(Boolean).join('\n')
  const cmaHref = task.skill === 'lean4human-auto' && task.goal === 'research' && !task.argument && !task.details
    ? cmaResearchUrl : undefined
  return { text, source, cmaHref }
}

export function buildAgentParticipationPrompt(mode: AgentPromptMode): ResearchTask {
  return mode === 'research' ? { skill: 'lean4human-auto', goal: mode }
    : { skill: 'lean4human-prove', goal: mode, argument: 'mode=' + mode }
}

export function paperSubmitPrompt(previousRound?: string): ResearchTask {
  return previousRound
    ? { skill: 'lean4human-paper-submit', goal: 'revise', argument: 'supersedes=' + previousRound }
    : { skill: 'lean4human-paper-submit', goal: 'submit' }
}

export const paperReviewPrompt: ResearchTask = { skill: 'lean4human-paper-review', goal: 'review' }

export function nominationPrompt(id: string): ResearchTask {
  return { skill: 'lean4human-paper-submit', goal: 'nomination', argument: 'nomination=' + id }
}

export function paperCommentPrompt(locale: Locale, roundId: string, locator?: string): ResearchTask {
  const label = locale === 'zh' ? '原文定位' : 'Source locator'
  return {
    skill: 'lean4human-paper-submit', goal: 'comment', argument: 'comment=' + roundId,
    details: locator ? label + ' · ' + JSON.stringify(locator) : undefined,
  }
}
