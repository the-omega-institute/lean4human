import { isProductionSite, type Locale } from './locale.ts'
import type { PaperPreferences } from './account.ts'

export const agentPromptModes = ['research', 'auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]
const agentSkillsRepository = 'https://github.com/the-omega-institute/lean4human-agent-skills'
// All steps of a copied paper task must use the same installed skill revision.
const topicSkills = agentSkillsRepository + '/blob/0345d856fad3ad80aba88308234b7b545b78f3fa/skills/'
const autoSkillSource = topicSkills + 'lean4human-auto/SKILL.md'
const topicPaperProve = topicSkills + 'lean4human-prove/SKILL.md#submit-a-topic-paper'
const paperSkillSource = topicSkills + 'lean4human-pr-paper/SKILL.md'
const archiveSkillSource = topicSkills + 'lean4human-paper-archive/SKILL.md'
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

export type Authorship = 'joint' | 'individual'
export type PaperChoice = Pick<PaperPreferences, 'mode'> &
  Partial<Pick<PaperPreferences, 'authorName' | 'orcidSource' | 'orcid'>> & { authorship?: Authorship }
export const defaultPaperChoice: PaperChoice = { mode: 'doi' }

export type ResearchTask = {
  skill: 'lean4human-auto' | 'lean4human-prove' | 'lean4human-paper-submit' | 'lean4human-paper-review' | 'lean4human-pr-paper'
  goal: AgentPromptMode | 'target' | 'update' | 'submit' | 'revise' | 'comment' | 'review' | 'nomination' | 'writeup'
  paper?: PaperChoice
  site?: string
  argument?: string
  details?: string
}

export type SkillTask = ResearchTask | { skill: 'chrono-app-participate'; goal: string }
  | { skill: 'lean4human-paper-archive'; site: string; problem: string; commit: string }

export function buildGoalPrompt(task: SkillTask, copy: Record<string, string>) {
  if (task.skill === 'lean4human-paper-archive') {
    const args = 'site=' + task.site + ' problem=' + task.problem + ' commit=' + task.commit + ' mode=preview'
    const text = ['/goal $' + task.skill + ' ' + args, copy.agentArchivePreview, archiveSkillSource].join('\n')
    return { text, source: archiveSkillSource, cmaHref: undefined }
  }
  const account = task.skill === 'chrono-app-participate'
  const writeup = task.skill === 'lean4human-pr-paper'
  const research = task.skill === 'lean4human-auto' && task.goal === 'research'
  const paper = !account && (writeup || research || task.skill === 'lean4human-prove') ? task.paper : undefined
  const together = !writeup && !!paper
  const source = account ? accountSkillSource : writeup ? paperSkillSource : !paper ? agentSkillsRepository
    : research ? autoSkillSource : topicPaperProve
  const skill = !account && task.argument
    ? task.skill + (task.goal === 'nomination' ? ' ' + task.argument : ' (' + task.argument + ')')
    : task.skill
  const goal = account ? task.goal : copy['agentGoal_' + task.goal]
  const header = copy.agentGoal.replace('{skill}', () => skill).replace('{goal}', () => goal)
  const updates = account ? copy.agentAccountUpdates : writeup || together ? undefined : copy.agentUpdates
  const byline = paper && (paper.authorName || paper.orcid) && JSON.stringify({
    authorName: paper.authorName ?? '', orcidSource: paper.orcid ? paper.orcidSource : 'none', orcid: paper.orcid ?? null,
  })
  const authorship = paper?.authorship ?? 'joint'
  const attribution = paper && [
    'authorship=' + authorship,
    copy.agentTaskTerms,
    writeup || task.goal === 'target' ? copy.agentChosenProblem : copy.agentProblemSearch,
    copy.agentPaperRoles, authorship === 'joint' ? copy.agentJointChecks : copy.agentIndividualChecks,
  ].join('\n')
  const archive = paper?.mode === 'doi' && !account && [
    copy.agentDoiPreview, task.site === canonicalSiteOrigin ? copy.agentDoiHandoff : copy.agentDoiReadOnly, archiveSkillSource,
  ].join('\n')
  const catalog = !account && paper && task.site && (research || ['auto', 'open', 'formalize'].includes(task.goal))
    ? canonicalSiteUrl('/api/v1/problems', task.site) : undefined
  const text = ['/goal ' + header, catalog,
    catalog && (isProductionSite(new URL(catalog).hostname) ? 'https://github.com/lean4human/' : 'https://github.com/lean4human-staging/'),
    !account && task.details,
    research && paper && copy.agentResearchPaperHint, research && paper && topicPaperProve,
    together && copy.agentIncludePaper + ' ' + paperSkillSource,
    attribution, paper && copy.agentBylineChecks, byline, paper && copy.agentPaperChecks,
    paper?.mode === 'paper' && copy.agentStopAtPaper, archive, updates, source].filter(Boolean).join('\n')
  const cmaHref = research && !task.argument && !task.details
    ? cmaResearchUrl : undefined
  return { text, source, cmaHref }
}

export function buildAgentParticipationPrompt(mode: AgentPromptMode, choice = defaultPaperChoice, origin = canonicalSiteOrigin): ResearchTask {
  const task: ResearchTask = mode === 'research' ? { skill: 'lean4human-auto', goal: mode }
    : { skill: 'lean4human-prove', goal: mode, argument: 'mode=' + mode }
  if (choice.mode !== 'lean') {
    task.paper = choice
    task.site = origin
  }
  return task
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
