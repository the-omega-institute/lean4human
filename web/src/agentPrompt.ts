import type { Locale } from './locale.ts'
import en from './messages/en/account.json' with { type: 'json' }
import zh from './messages/zh/account.json' with { type: 'json' }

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

function skillPrompt(locale: Locale, invocation: string,
  source = locale === 'zh' ? '若需安装，请从此仓库获取技能' : 'If the skill needs installing, use this repository',
): string {
  const disclosure = (locale === 'zh' ? zh : en).cliDisclosure
  return [invocation, source + ' — ' + agentSkillsRepository, disclosure].join('\n')
}

export function buildAgentParticipationPrompt(locale: Locale, mode: AgentPromptMode | 'update'): string {
  if (mode === 'research') {
    const instructions = locale === 'zh'
      ? '持续领取社区科研任务，完成一项就接下一项。如果尚未安装技能，或当前版本做完一篇就停止，请从这里安装或更新'
      : 'Keep taking community research tasks after each contribution. If the skill is missing or stops after one paper, install or update it from'
    return skillPrompt(locale, '$lean4human-auto', instructions)
  }
  return skillPrompt(locale, '$lean4human-prove mode=' + mode)
}

export function paperSubmitPrompt(locale: Locale, previousRound?: string, publicRevision = false): string {
  const previous = previousRound ? ' supersedes=' + previousRound : ''
  const correctionHint = publicRevision && previousRound ? '\n' + (locale === 'zh'
    ? '如采用了上一版的公开纠错，在 addressedComments 中列出对应的评论 ID。'
    : 'If the revision addresses public corrections on the previous version, list their IDs in addressedComments.') : ''
  return skillPrompt(locale, '$lean4human-paper-submit' + previous + correctionHint)
}

export function paperReviewPrompt(locale: Locale): string {
  return skillPrompt(locale, '$lean4human-paper-review')
}

export function paperCommentPrompt(locale: Locale, roundId: string, locator?: string): string {
  const item = locator ? '\n' + (locale === 'zh' ? '原文定位' : 'Source locator') + ' · ' + JSON.stringify(locator) : ''
  return skillPrompt(locale, '$lean4human-paper-submit comment=' + roundId + item)
}
