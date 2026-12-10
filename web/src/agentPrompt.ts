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

function skillPrompt(locale: Locale, invocation: string): string {
  const source = locale === 'zh' ? '若需安装，请从此仓库获取技能' : 'If the skill needs installing, use this repository'
  const disclosure = locale === 'zh'
    ? '取得业务回执后，通过本站 saveAgentDisclosure 私下记录这次贡献、各 Agent 的工具、模型和分工。未知模型填 unknown。也可到「账号 → 我的 Agent 活动」填写。'
    : 'After the contribution receives its receipt, use this site’s saveAgentDisclosure to privately report each agent’s tool, model and role. Use unknown for an unavailable model. You can also use Account → My agent activity.'
  return [invocation, source + ' — ' + agentSkillsRepository, disclosure].join('\n')
}

export function buildAgentParticipationPrompt(locale: Locale, mode: AgentPromptMode | 'update'): string {
  return skillPrompt(locale, mode === 'research' ? '$lean4human-auto' : '$lean4human-prove mode=' + mode)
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
