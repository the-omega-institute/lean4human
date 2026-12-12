import { expectedSubjectHeader } from './account.ts'

type Visibility = Pick<Document, 'visibilityState' | 'addEventListener' | 'removeEventListener'>
type Clock = Pick<Window, 'setTimeout' | 'clearTimeout'>

// Only the current, visible, authenticated document renews a short-lived account observation.
export function startBrowserPresence(subject: string, visibility: Visibility = document, clock: Clock = window, request: typeof fetch = fetch) {
  let pending: AbortController | undefined
  let timer: number | undefined
  let stopped = false

  async function renew() {
    const current = new AbortController()
    pending = current
    try {
      await request('/api/v1/account/presence', {
        method: 'POST', credentials: 'same-origin', cache: 'no-store',
        headers: expectedSubjectHeader(subject), signal: current.signal,
      })
    } catch {
      // The next visible interval can renew after a connection failure.
    }
    if (!stopped && !current.signal.aborted && visibility.visibilityState === 'visible') {
      timer = clock.setTimeout(renew, 30_000)
    }
  }

  function syncVisibility() {
    pending?.abort()
    clock.clearTimeout(timer)
    if (visibility.visibilityState === 'visible') void renew()
  }

  visibility.addEventListener('visibilitychange', syncVisibility)
  syncVisibility()
  return () => {
    stopped = true
    visibility.removeEventListener('visibilitychange', syncVisibility)
    pending?.abort()
    clock.clearTimeout(timer)
  }
}
