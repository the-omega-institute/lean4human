import { validAppearance, validService } from './browserPolicy.ts'

export const layouts = ['workspace', 'gallery', 'focus', 'corporate'] as const
export const themes = ['nyx', 'cma', 'chronoai'] as const

export type Layout = typeof layouts[number]
export type Theme = typeof themes[number]
export type AgentService = { id: string; catalogSlug?: string }
export type AppConfig = { name: string; permissionNamespace: string; layout: Layout; theme: Theme; assistant?: boolean; agentService?: AgentService }

export function isAppConfig(value: unknown): value is AppConfig {
  if (!value || typeof value !== 'object') return false
  const record = value as Record<string, unknown>
  const service = record.agentService as Partial<AgentService> | null | undefined
  const validId = typeof service?.id === 'string' && service.id.length > 0
  const slug = service?.catalogSlug
  const validSlug = slug === undefined || (typeof slug === 'string' && /^[a-z0-9][a-z0-9-]{0,127}$/.test(slug))
  const name = record.name
  const validName = typeof name === 'string' && name.length > 0 && name === name.trim() &&
    [...name].length <= 80 && !/\p{Cc}/u.test(name)
  return typeof record.permissionNamespace === 'string' && /^[a-z][a-z0-9-]{0,63}$/.test(record.permissionNamespace) &&
    validAppearance(validName, layouts.some(id => id === record.layout), themes.some(id => id === record.theme),
    record.assistant === undefined || typeof record.assistant === 'boolean', validService(service !== undefined, validId, validSlug))
}
