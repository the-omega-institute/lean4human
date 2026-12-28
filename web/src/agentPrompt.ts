import type { Locale } from './locale.ts'
export const researchScopes = ['research', 'proof', 'inventory', 'paper', 'joint', 'identity', 'transfer', 'github', 'zenodo'] as const
export type ResearchScope = typeof researchScopes[number]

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
  researchScopes?: readonly ResearchScope[]
  site?: string
}

export type SkillTask = ResearchTask | { skill: 'chrono-app-participate'; goal: string }

export function buildGoalPrompt(task: SkillTask, copy: Record<string, string>) {
  const account = task.skill === 'chrono-app-participate'
  const source = account ? accountSkillSource : agentSkillsRepository
  const skill = !account && task.argument
    ? task.skill + (task.goal === 'nomination' ? ' ' + task.argument : ' (' + task.argument + ')')
    : task.skill
  const goal = account ? task.goal : copy['agentGoal_' + task.goal]
  const research = task.skill === 'lean4human-auto' && task.goal === 'research'
  const scopes = research ? researchScopes.filter(item => task.researchScopes?.includes(item)) : undefined
  const limits = scopes?.includes('research')
    ? copy.agentStanding.replace('{scopes}', () => scopes.join(', ')) : copy.agentPrivate
  const bounded = research
    ? [goal, limits, copy.agentReview, canonicalSiteUrl(copy.agentAgreementPath, task.site)].join(' ') : goal
  const header = copy.agentGoal.replace('{skill}', () => skill).replace('{goal}', () => bounded)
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
