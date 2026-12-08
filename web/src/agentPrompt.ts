import type { Locale } from './locale.ts'

export const agentPromptModes = ['auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]
export const agentSkillsRepository = 'https://github.com/the-omega-institute/lean4human-agent-skills'

function skillPrompt(locale: Locale, invocation: string): string {
  const source = locale === 'zh' ? '若需安装，请从此仓库获取技能' : 'If the skill needs installing, use this repository'
  return invocation + '\n' + source + ' — ' + agentSkillsRepository
}

export function buildAgentParticipationPrompt(locale: Locale, mode: AgentPromptMode | 'update'): string {
  return skillPrompt(locale, '$lean4human-prove mode=' + mode)
}

export function paperSubmitPrompt(locale: Locale, previousRound?: string): string {
  const previous = previousRound ? ' supersedes=' + previousRound : ''
  return skillPrompt(locale, '$lean4human-paper-submit' + previous)
}

export function paperReviewPrompt(locale: Locale): string {
  return skillPrompt(locale, '$lean4human-paper-review')
}

export function paperCommentPrompt(locale: Locale, roundId: string, locator?: string): string {
  const item = locator ? '\n' + (locale === 'zh' ? '原文定位' : 'Source locator') + ' · ' + JSON.stringify(locator) : ''
  return skillPrompt(locale, '$lean4human-paper-submit comment=' + roundId + item)
}
