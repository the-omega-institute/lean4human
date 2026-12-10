import type { Locale } from './locale.ts'

export const agentPromptModes = ['research', 'auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]
export const agentSkillsRepository = 'https://github.com/the-omega-institute/lean4human-agent-skills'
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

export function buildAgentParticipationPrompt(mode: AgentPromptMode | 'update'): string {
  return mode === 'research' ? '$lean4human-auto' : '$lean4human-prove mode=' + mode
}

export function paperSubmitPrompt(previousRound?: string): string {
  return previousRound ? '$lean4human-paper-submit supersedes=' + previousRound : '$lean4human-paper-submit'
}

export const paperReviewPrompt = '$lean4human-paper-review'

export function paperCommentPrompt(locale: Locale, roundId: string, locator?: string): string {
  const command = '$lean4human-paper-submit comment=' + roundId
  if (!locator) return command
  const label = locale === 'zh' ? '原文定位' : 'Source locator'
  return command + '\n' + label + ' · ' + JSON.stringify(locator)
}
