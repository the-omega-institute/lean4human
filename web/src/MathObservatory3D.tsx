import { useEffect, useRef, useState } from 'react'
import { RotateCcw } from 'lucide-react'
import type { Locale } from './locale'
import { messages } from './messages'
import { getMathSpecimenInfo, mathSpecimenIds } from './mathModels'
import type { MathSpecimenId } from './mathModels'
import { createGlObservatory } from './observatoryGl'
import { createCanvasObservatory } from './observatoryCanvas'
import './observatory3d.css'

type Engine = 'webgl2' | 'canvas2d'
type Control = { select(id: MathSpecimenId): void; calm(value: boolean): void; reset(): void }

const specimenNames: Record<MathSpecimenId, string> = {
  hopf: 'observatoryHopf',
  'arc-cell': 'observatoryArcCell',
  klein: 'observatoryKlein',
  'golden-breath': 'observatoryGoldenBreath',
}
const reducedMotionQuery = '(prefers-reduced-motion: reduce)'
const minPitch = 0.1
const maxPitch = 1.0
const dragRate = 0.0085 // radians per CSS pixel
const maxSpin = 4 // radians per second after a fling
const inertiaDamping = 4.2 // velocity decay per second
const resetSeconds = 0.7
const flingWindow = 90 // ms; a slower release does not fling

const clampPitch = (pitch: number) => Math.min(maxPitch, Math.max(minPitch, pitch))
const clampSpin = (speed: number) => Math.min(maxSpin, Math.max(-maxSpin, speed))
const ease = (t: number) => t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2
// The yaw that reaches `to` from `from` by the shorter way around.
const nearestTurn = (from: number, to: number) => from + Math.atan2(Math.sin(to - from), Math.cos(to - from))

function prefersReducedMotion() {
  return typeof window.matchMedia === 'function' && window.matchMedia(reducedMotionQuery).matches
}

export function MathObservatory3D({ locale, defaultSpecimen = 'hopf', variant = 'vitrine', className }: {
  locale: Locale; defaultSpecimen?: MathSpecimenId; variant?: 'vitrine' | 'monument'; className?: string
}) {
  const copy = messages(locale, 'home')
  const [specimen, setSpecimen] = useState<MathSpecimenId>(defaultSpecimen)
  const [calm, setCalm] = useState(prefersReducedMotion)
  const [engine, setEngine] = useState<Engine>('webgl2')
  const region = useRef<HTMLElement>(null)
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const azimuth = useRef<HTMLElement>(null)
  const elevation = useRef<HTMLElement>(null)
  const control = useRef<Control | null>(null)
  // Read when a renderer starts, including after a switch to the Canvas2D fallback.
  const latest = useRef({ specimen: defaultSpecimen, calm })

  useEffect(() => {
    const canvas = canvasRef.current
    const host = region.current
    if (!canvas || !host) return
    const start = latest.current
    const renderer = engine === 'webgl2'
      ? createGlObservatory(canvas, start.specimen, () => setEngine('canvas2d'))
      : createCanvasObservatory(canvas, start.specimen)
    if (!renderer) {
      // A canvas that already holds a WebGL2 context cannot give a 2D one, so the fallback gets a new canvas.
      if (engine === 'webgl2') setEngine('canvas2d')
      return
    }

    const reducedMotion = window.matchMedia(reducedMotionQuery)
    let current = start.specimen
    let info = getMathSpecimenInfo(current)
    let still = start.calm
    let yaw = info.defaultYaw, pitch = info.defaultPitch, time = 0
    let yawVelocity = 0, pitchVelocity = 0
    let drag: { id: number; x: number; y: number; at: number } | null = null
    let tween: { fromYaw: number; fromPitch: number; toYaw: number; toPitch: number; progress: number } | null = null
    let inView = true
    let pageVisible = document.visibilityState !== 'hidden'
    let frame = 0
    let previous: number | null = null
    let shown = ''

    function readout() {
      const az = Math.round(((yaw * 180 / Math.PI) % 360 + 360) % 360) % 360
      const el = Math.round(pitch * 180 / Math.PI)
      const text = az + ':' + el
      if (text === shown) return
      shown = text
      if (azimuth.current) azimuth.current.textContent = String(az).padStart(3, '0') + '°'
      if (elevation.current) elevation.current.textContent = '+' + String(el).padStart(2, '0') + '°'
    }

    function paint() {
      renderer!.renderFrame({ time, yaw, pitch })
      readout()
    }

    function moving() {
      return !still || drag !== null || tween !== null || Math.abs(yawVelocity) + Math.abs(pitchVelocity) > 1e-3
    }

    function request() {
      if (!frame && inView && pageVisible) frame = requestAnimationFrame(tick)
    }

    function halt() {
      cancelAnimationFrame(frame)
      frame = 0
      previous = null
    }

    function tick(now: number) {
      frame = 0
      const dt = previous === null ? 0 : Math.min((now - previous) / 1000, 0.05)
      previous = now
      if (tween) {
        tween.progress = Math.min(1, tween.progress + dt / resetSeconds)
        const k = ease(tween.progress)
        yaw = tween.fromYaw + (tween.toYaw - tween.fromYaw) * k
        pitch = tween.fromPitch + (tween.toPitch - tween.fromPitch) * k
        if (tween.progress >= 1) tween = null
      } else if (!drag) {
        yaw += yawVelocity * dt
        pitch = clampPitch(pitch + pitchVelocity * dt)
        const decay = Math.exp(-inertiaDamping * dt)
        yawVelocity *= decay
        pitchVelocity *= decay
        if (!still) yaw += info.orbitSpeed * dt
      }
      // Calm freezes the levitation, the constellation and the floor pulse too.
      if (!still) time += dt
      paint()
      if (moving()) request()
      else previous = null
    }

    function aim(toYaw: number, toPitch: number) {
      yawVelocity = pitchVelocity = 0
      if (reducedMotion.matches) {
        tween = null
        yaw = toYaw
        pitch = toPitch
        paint()
        return
      }
      tween = { fromYaw: yaw, fromPitch: pitch, toYaw: nearestTurn(yaw, toYaw), toPitch, progress: 0 }
      request()
    }

    function pointerDown(event: PointerEvent) {
      if (event.pointerType === 'mouse' && event.button !== 0) return
      drag = { id: event.pointerId, x: event.clientX, y: event.clientY, at: event.timeStamp }
      tween = null
      yawVelocity = pitchVelocity = 0
      canvas!.setPointerCapture(event.pointerId)
      canvas!.dataset.dragging = ''
      request()
    }

    function pointerMove(event: PointerEvent) {
      if (!drag || event.pointerId !== drag.id) return
      const dx = event.clientX - drag.x
      const dy = event.clientY - drag.y
      const seconds = Math.max((event.timeStamp - drag.at) / 1000, 1 / 240)
      yaw -= dx * dragRate
      pitch = clampPitch(pitch + dy * dragRate)
      yawVelocity = clampSpin(-dx * dragRate / seconds)
      pitchVelocity = clampSpin(dy * dragRate / seconds)
      drag = { id: drag.id, x: event.clientX, y: event.clientY, at: event.timeStamp }
      request()
    }

    function pointerEnd(event: PointerEvent) {
      if (!drag || event.pointerId !== drag.id) return
      if (reducedMotion.matches || event.timeStamp - drag.at > flingWindow) yawVelocity = pitchVelocity = 0
      drag = null
      delete canvas!.dataset.dragging
      if (canvas!.hasPointerCapture(event.pointerId)) canvas!.releasePointerCapture(event.pointerId)
      request()
    }

    function reset() {
      aim(info.defaultYaw, info.defaultPitch)
    }

    function pageChange() {
      pageVisible = document.visibilityState !== 'hidden'
      if (pageVisible) request()
      else halt()
    }

    const visibility = new IntersectionObserver(entries => {
      inView = entries[entries.length - 1].isIntersecting
      if (inView) request()
      else halt()
    })
    visibility.observe(host)
    document.addEventListener('visibilitychange', pageChange)
    canvas.addEventListener('pointerdown', pointerDown)
    canvas.addEventListener('pointermove', pointerMove)
    canvas.addEventListener('pointerup', pointerEnd)
    canvas.addEventListener('pointercancel', pointerEnd)
    canvas.addEventListener('dblclick', reset)

    control.current = {
      select(id) {
        if (id === current) return
        current = id
        info = getMathSpecimenInfo(id)
        renderer.setSpecimen(id)
        aim(info.defaultYaw, info.defaultPitch)
      },
      calm(value) {
        still = value
        request()
      },
      reset,
    }
    // Draw the first frame now, so a calm or reduced-motion visitor sees a finished still.
    paint()
    request()

    return () => {
      control.current = null
      halt()
      visibility.disconnect()
      document.removeEventListener('visibilitychange', pageChange)
      canvas.removeEventListener('pointerdown', pointerDown)
      canvas.removeEventListener('pointermove', pointerMove)
      canvas.removeEventListener('pointerup', pointerEnd)
      canvas.removeEventListener('pointercancel', pointerEnd)
      canvas.removeEventListener('dblclick', reset)
      renderer.dispose()
    }
  }, [engine])

  useEffect(() => {
    latest.current.specimen = specimen
    control.current?.select(specimen)
  }, [specimen])

  useEffect(() => {
    latest.current.calm = calm
    control.current?.calm(calm)
  }, [calm])

  // Turning on reduced motion while the page is open stops the orbit as well.
  useEffect(() => {
    const query = window.matchMedia(reducedMotionQuery)
    const follow = () => { if (query.matches) setCalm(true) }
    query.addEventListener('change', follow)
    return () => query.removeEventListener('change', follow)
  }, [])

  const info = getMathSpecimenInfo(specimen)
  const name = copy[specimenNames[specimen]]
  const ordinal = new Intl.NumberFormat(locale, { minimumIntegerDigits: 2 })
  const source = 'trureturing-books/' + info.sourceBook + '/viz/' + info.sourceSlug

  return <section ref={region} className={className ? 'observatory3d ' + className : 'observatory3d'}
    data-variant={variant} data-engine={engine} aria-label={copy.observatoryLabel}>
    <div className="observatory3d-stage">
      <canvas key={engine} ref={canvasRef} className="observatory3d-canvas" role="img"
        aria-label={copy.observatoryCanvas.replace('{name}', name).replace('{formula}', info.formula)} />
      {(['top-left', 'top-right', 'bottom-left', 'bottom-right'] as const).map(corner =>
        <span key={corner} className="observatory3d-reticle" data-corner={corner} aria-hidden="true" />)}
      <div className="observatory3d-hud">
        <p className="observatory3d-telemetry">
          <span className="observatory3d-title">
            <span className="observatory3d-formula" translate="no">{info.formula}</span>
            <span className="observatory3d-name">{name}</span>
          </span>
          <span className="observatory3d-source" translate="no" title={source}>trureturing-books</span>
        </p>
        <div className="observatory3d-controls">
          <span className="observatory3d-azel" aria-hidden="true">
            AZ <b ref={azimuth}>000°</b> EL <b ref={elevation}>+00°</b>
          </span>
          <button type="button" className="observatory3d-motion" aria-pressed={calm} aria-label={copy.observatoryCalm}
            onClick={() => setCalm(value => !value)}>
            <span data-active={calm || undefined}>{copy.observatoryCalm}</span>
            <span aria-hidden="true">/</span>
            <span data-active={!calm || undefined}>{copy.observatoryOrbit}</span>
          </button>
          <button type="button" className="observatory3d-reset" aria-label={copy.observatoryReset} title={copy.observatoryReset}
            onClick={() => control.current?.reset()}>
            <RotateCcw size={13} aria-hidden="true" />
          </button>
        </div>
      </div>
    </div>
    <div className="observatory3d-strip">
      <div className="observatory3d-specimens" role="group" aria-label={copy.observatorySpecimens}>
        {mathSpecimenIds.map((id, index) => <button key={id} type="button" aria-pressed={id === specimen} onClick={() => setSpecimen(id)}>
          <span className="observatory3d-index" aria-hidden="true">{ordinal.format(index + 1)}</span>
          <span>{copy[specimenNames[id]]}</span>
        </button>)}
      </div>
      <p className="observatory3d-hint">{copy.observatoryHint}</p>
    </div>
  </section>
}
