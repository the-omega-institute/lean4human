import type { Locale } from './locale.ts'
import type { PaperPreferences } from './account.ts'

export const agentPromptModes = ['research', 'auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]
const agentSkillsRepository = 'https://github.com/the-omega-institute/lean4human-agent-skills'
const skillsRevision = '146825849fad279a20df5fe95b9de475c0537f72'
const cmaResearchUrl = 'https://cma.nyxid.ai/api/v1/triggers/public/pub_e9ed71612d334cf58b839cd4cc8e2856/open/plc_bd19ee4ba13244999f0657e618a68e84'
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

export type PaperChoice = Pick<PaperPreferences, 'mode'> &
  Partial<Pick<PaperPreferences, 'authorName' | 'orcidSource' | 'orcid'>>

export type TopicTask = {
  skill: 'lean4human-auto' | 'lean4human-prove' | 'lean4human-pr-paper'
  site: string
  paper?: PaperChoice
  argument?: string
  problem?: string
  target?: string
  merge?: string
}

export type ResearchTask = {
  skill: 'lean4human-paper-submit' | 'lean4human-paper-review'
  goal: 'submit' | 'revise' | 'comment' | 'review' | 'nomination'
  argument?: string
  details?: string
}

export type SkillTask = TopicTask | ResearchTask | { skill: 'chrono-app-participate'; goal: string }
  | { skill: 'lean4human-paper-archive'; site: string; problem: string; commit: string }

export function buildGoalPrompt(task: SkillTask, copy: Record<string, string>) {
  if ('site' in task) {
    const source = agentSkillsRepository + '/blob/' + skillsRevision + '/skills/' + task.skill + '/SKILL.md'
    const archive = task.skill === 'lean4human-paper-archive'
    const paper = archive ? undefined : task.paper
    // The skill owns the defaults. Send only a narrower saved scope and public byline candidates.
    const command = [
      '/goal $' + task.skill, !archive && task.argument, 'site=' + task.site,
      task.problem && 'problem=' + task.problem, !archive && task.target && 'target=' + task.target,
      !archive && task.merge && 'merge=' + task.merge, archive && 'commit=' + task.commit,
      paper && paper.mode !== 'doi' && 'paper=' + paper.mode, 'skills=' + skillsRevision,
    ].filter(Boolean).join(' ')
    const byline = paper && paper.mode !== 'lean' && (paper.authorName || paper.orcid) && JSON.stringify({
      authorName: paper.authorName ?? '', orcidSource: paper.orcid ? paper.orcidSource : 'none', orcid: paper.orcid ?? null,
    })
    const cmaHref = task.skill === 'lean4human-auto' && !task.argument && !task.problem ? cmaResearchUrl : undefined
    return { text: byline ? command + '\n' + byline : command, source, cmaHref }
  }
  const account = task.skill === 'chrono-app-participate'
  const source = account ? accountSkillSource : agentSkillsRepository
  const skill = !account && task.argument
    ? task.skill + (task.goal === 'nomination' ? ' ' + task.argument : ' (' + task.argument + ')')
    : task.skill
  const goal = account ? task.goal : copy['agentGoal_' + task.goal]
  const header = copy.agentGoal.replace('{skill}', () => skill).replace('{goal}', () => goal)
  const updates = account ? copy.agentAccountUpdates : copy.agentUpdates
  const text = ['/goal ' + header, !account && task.details, updates, source].filter(Boolean).join('\n')
  return { text, source, cmaHref: undefined }
}

export function buildAgentParticipationPrompt(mode: AgentPromptMode, paper?: PaperChoice, site = canonicalSiteOrigin): TopicTask {
  return mode === 'research' ? { skill: 'lean4human-auto', site, paper }
    : { skill: 'lean4human-prove', argument: 'mode=' + mode, site, paper }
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
