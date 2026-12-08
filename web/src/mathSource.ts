// Keep an author's surrounding prose outside math mode. Bare quotes may contain only a formula.
export function mathRenderSource(text: string, allowBare: boolean): string | null {
  if (/\$|\\(?:\(|\[)/.test(text)) return text
  if (!allowBare || !/\\[a-zA-Z]+|[\^_]/.test(text)) return null
  const outsideCommands = text
    .replace(/\\(?:text|operatorname)\{[^{}]*\}/g, ' ')
    .replace(/\\[a-zA-Z]+/g, ' ')
  if (/\p{L}{2,}/u.test(outsideCommands)) return null
  return '\\[' + text + '\\]'
}

export function bareDisplayLine(line: string): boolean {
  if (!/^\s*\\displaystyle\b/.test(line)) return false
  const source = mathRenderSource(line, true)
  return source !== null && source !== line
}
