import { useCallback, useState } from 'react'
import { readResearchPresence, type ResearchPresence } from './researchPresence'
import { usePaperRefresh } from './usePaperRefresh'

export function useResearchPresence() {
  const [sample, setSample] = useState<ResearchPresence | 'loading' | 'unavailable'>('loading')
  const read = useCallback(async (signal: AbortSignal) => {
    try {
      const next = await readResearchPresence(signal)
      if (!signal.aborted) setSample(next)
    } catch (error) {
      if (!signal.aborted) setSample('unavailable')
      throw error
    }
  }, [])
  const retry = usePaperRefresh(read, true, 15_000)
  return { sample, retry }
}
