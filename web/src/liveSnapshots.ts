// A subscription owns one socket and one reconnect timer for the lifetime of a page.
export type OpenSocket = (path: string) => WebSocket

function browserSocket(path: string) {
  const url = new URL(path, window.location.href)
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
  return new WebSocket(url)
}

export function reconnectReadDelay() {
  return 1000 + Math.random() * 4000
}

export function subscribeJson(
  path: string, receive: (value: unknown) => void, disconnected: () => void,
  open: OpenSocket | undefined = typeof window === 'undefined' || typeof WebSocket === 'undefined' ? undefined : browserSocket,
) {
  let socket: WebSocket | undefined
  let timer: ReturnType<typeof setTimeout>
  let retryDelay = 1000
  let stopped = false

  function retry() {
    if (stopped) return
    timer = setTimeout(connect, retryDelay * (0.5 + Math.random() / 2))
    retryDelay = Math.min(retryDelay * 2, 60_000)
  }
  function connect() {
    if (!open || stopped) return
    let next: WebSocket
    try { next = open(path) } catch { retry(); return }
    socket = next
    let received = false
    function lost() {
      if (socket !== next) return
      socket = undefined
      next.onmessage = null
      next.onclose = null
      next.onerror = null
      next.close()
      if (received) disconnected()
      retry()
    }
    next.onclose = lost
    next.onerror = lost
    next.onmessage = event => {
      if (socket !== next) return
      try {
        receive(JSON.parse(event.data))
        received = true
        retryDelay = 1000
      } catch { lost() }
    }
  }

  connect()
  return () => {
    stopped = true
    clearTimeout(timer)
    const previous = socket
    socket = undefined
    previous?.close()
  }
}

export type SnapshotState<T> = { snapshot: T | null; status: 'loading' | 'ready' | 'delayed' | 'error' }

const tenMinutes = 10 * 60 * 1000
const publicationGrace = 15_000

export function watchPublicSnapshot<T extends { updatedAt?: string }>(
  path: string, decode: (data: unknown) => T, publish: (state: SnapshotState<T>) => void,
  request = fetch, open?: OpenSocket,
) {
  let snapshot: T | null = null
  let pending: AbortController | undefined
  let timer: ReturnType<typeof setTimeout>
  let stopped = false
  let streaming: false | 'ready' | 'delayed' = false
  let clockOffset = 0

  function schedule(delay: number, followup = true) {
    clearTimeout(timer)
    if (!streaming) timer = setTimeout(() => void refresh(followup), delay)
  }

  function display(result: T | null, followup = true, fromStream = false) {
    const now = Date.now() + clockOffset
    const windowStart = now - now % tenMinutes
    const untilBoundary = windowStart + tenMinutes - now
    // One subscription delivers the producer's committed order. Different
    // producers can have different clocks following a lease handoff.
    if (result && (fromStream || !snapshot?.updatedAt || (result.updatedAt && Date.parse(result.updatedAt) >= Date.parse(snapshot.updatedAt)))) {
      snapshot = result
    }
    // An unchanged result can span many windows. Only an explicit failure
    // from its producer makes a previously accepted snapshot delayed.
    const status = result ? (streaming || 'ready') : snapshot ? 'delayed' : 'error'
    if (!result && followup && publicationGrace < untilBoundary) schedule(publicationGrace, false)
    else schedule(untilBoundary)
    publish({ snapshot, status })
  }

  async function refresh(followup = true) {
    if (stopped) return
    schedule(tenMinutes - (Date.now() + clockOffset) % tenMinutes)
    pending?.abort()
    const current = new AbortController()
    pending = current
    publish({ snapshot, status: 'loading' })
    try {
      const response = await request(path, {
        credentials: 'omit', cache: 'no-store', headers: { Accept: 'application/json' }, signal: current.signal,
      })
      if (!response.ok && response.status !== 503) throw new Error('Snapshot unavailable')
      const result = response.status === 503 ? null : decode(await response.json())
      if (current.signal.aborted) return
      const date = Date.parse(response.headers.get('Date') ?? '')
      if (Number.isFinite(date)) clockOffset = date - Date.now()
      display(result, followup)
    } catch {
      if (!current.signal.aborted) publish({ snapshot, status: 'error' })
    }
  }

  void refresh()
  const unsubscribe = subscribeJson(path + '/live', data => {
    if (typeof data === 'object' && data !== null && 'type' in data && data.type === 'unavailable') {
      // A cold replica can report this while HTTP is reading a published snapshot.
      if (streaming) {
        streaming = 'delayed'
        display(null)
      }
      return
    }
    const result = decode(data)
    streaming = 'ready'
    pending?.abort()
    display(result, true, true)
  }, () => {
    if (!streaming) return
    streaming = false
    schedule(reconnectReadDelay())
  }, open)
  return {
    refresh,
    stop() {
      stopped = true
      unsubscribe()
      clearTimeout(timer)
      pending?.abort()
    },
  }
}
