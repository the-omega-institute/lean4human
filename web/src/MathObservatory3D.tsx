import { useEffect, useRef, useState } from 'react'
import { sampleSpecimenCycle, shuffleSpecimenCycle } from './mathModels'
import type { MathSpecimenId } from './mathModels'
import { createGlObservatory, type ObservatoryRenderer } from './observatoryGl'
import { createCanvasObservatory } from './observatoryCanvas'
import './observatory3d.css'

type Engine = 'webgl2' | 'canvas2d'
type Playback = { time: number; opening: MathSpecimenId; cycle: MathSpecimenId[]; cycleIndex: number }

const reducedMotionQuery = '(prefers-reduced-motion: reduce)'
const finePointerQuery = '(any-pointer: fine)'
const parallaxYaw = 3.5 * Math.PI / 180
const parallaxPitch = 1.6 * Math.PI / 180
const parallaxEase = 2.4 // per second: the view settles about a second after the pointer stops
const maxStep = 0.05 // seconds; a long gap between frames does not jump the scene

// Decorative orrery of the four trureturing-books structures behind a hero.
// It takes no input and carries no text: assistive technology skips it and the
// pointer passes through. A pointer moving anywhere on the page tilts the view
// slightly; reduced motion shows one still frame.
export function MathObservatory3D({ className }: { className?: string }) {
  const [engine, setEngine] = useState<Engine>('webgl2')
  const hostRef = useRef<HTMLDivElement>(null)
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const playbackRef = useRef<Playback | null>(null)

  useEffect(() => {
    const canvas = canvasRef.current
    const host = hostRef.current
    if (!canvas || !host) return
    let renderer: ObservatoryRenderer | null = null

    if (!playbackRef.current) {
      const cycle = shuffleSpecimenCycle()
      playbackRef.current = { time: 0, opening: cycle[0], cycle, cycleIndex: 0 }
    }
    const playback = playbackRef.current
    const reducedMotion = window.matchMedia(reducedMotionQuery)
    const finePointer = window.matchMedia(finePointerQuery).matches
    let still = reducedMotion.matches
    let inView = false
    let pageVisible = document.visibilityState !== 'hidden'
    let yaw = 0, pitch = 0, aimYaw = 0, aimPitch = 0
    let frame = 0
    let previous: number | null = null

    const paint = () => {
      const time = still ? 0 : playback.time
      const { stepIndex, opacity, scale, floorPulse } = sampleSpecimenCycle(time)
      const count = playback.cycle.length
      const cycleIndex = Math.floor(stepIndex / count)
      if (!still && cycleIndex > playback.cycleIndex) {
        playback.cycle = shuffleSpecimenCycle(playback.cycle[count - 1])
        playback.cycleIndex = cycleIndex
      }
      const specimen = still ? playback.opening : playback.cycle[stepIndex % count]
      renderer?.renderFrame({ time, yaw, pitch, specimen, opacity, scale, floorPulse })
    }
    const running = () => !still && inView && pageVisible

    function tick(now: number) {
      frame = 0
      const dt = previous === null ? 0 : Math.min((now - previous) / 1000, maxStep)
      previous = now
      playback.time += dt
      const settle = 1 - Math.exp(-parallaxEase * dt)
      yaw += (aimYaw - yaw) * settle
      pitch += (aimPitch - pitch) * settle
      paint()
      if (running()) frame = requestAnimationFrame(tick)
      else previous = null
    }

    const follow = () => {
      // Let the page start its data requests before creating the graphics context.
      if (inView && pageVisible && !renderer) {
        renderer = engine === 'webgl2'
          ? createGlObservatory(canvas, () => setEngine('canvas2d'))
          : createCanvasObservatory(canvas)
        if (!renderer) {
          if (engine === 'webgl2') setEngine('canvas2d')
          return
        }
        paint()
      }
      if (running()) {
        if (!frame) frame = requestAnimationFrame(tick)
        return
      }
      cancelAnimationFrame(frame)
      frame = 0
      previous = null
    }

    function look(event: PointerEvent) {
      if (still || event.pointerType === 'touch') return
      aimYaw = (event.clientX / Math.max(window.innerWidth, 1) * 2 - 1) * parallaxYaw
      aimPitch = (event.clientY / Math.max(window.innerHeight, 1) * 2 - 1) * parallaxPitch
    }

    function motionChange() {
      still = reducedMotion.matches
      if (still) {
        // Settle on the resting view at once rather than drifting there.
        aimYaw = aimPitch = yaw = pitch = 0
        paint()
      }
      follow()
    }

    function pageChange() {
      pageVisible = document.visibilityState !== 'hidden'
      follow()
    }

    const visibility = new IntersectionObserver(entries => {
      inView = entries[entries.length - 1].isIntersecting
      follow()
    })
    visibility.observe(host)
    document.addEventListener('visibilitychange', pageChange)
    reducedMotion.addEventListener('change', motionChange)
    if (finePointer) window.addEventListener('pointermove', look, { passive: true })

    return () => {
      cancelAnimationFrame(frame)
      frame = 0
      visibility.takeRecords()
      visibility.disconnect()
      document.removeEventListener('visibilitychange', pageChange)
      reducedMotion.removeEventListener('change', motionChange)
      window.removeEventListener('pointermove', look)
      renderer?.dispose()
    }
  }, [engine])

  return <div ref={hostRef} className={className ? 'observatory3d ' + className : 'observatory3d'} data-engine={engine} aria-hidden="true">
    {/* A disposed renderer releases its context, so a new engine gets a fresh canvas. */}
    <canvas key={engine} ref={canvasRef} className="observatory3d-canvas" />
  </div>
}
