// Canvas2D fallback for the orrery when WebGL2 is unavailable. It draws the same
// scene as observatoryGl.ts with the same camera: the constellation, the
// astrolabe deck, and one structure drawn with low-detail shaded faces and
// crease edges, ordered back to front each frame.
import { buildConstellationField, buildMathSpecimen, projectWorldPoint } from './mathModels'
import type { MathMaterialSlot, StarPoint } from './mathModels'
import {
  abyss, auraGold, canvasPixelRatio, cardinalEvery, constellationModel, coolSlate, engravedGold, fillLight, floorPulseGlow,
  floorRadius, floorY, keyLight, materials, observatoryCamera, orbitRings, outerRing, pearl, sculptureModel, starCount, tickCount,
} from './observatoryGl'
import type { ObservatoryFrame, ObservatoryRenderer, Vec3 } from './observatoryGl'

type Projected = { x: number; y: number }
// A face or an edge; items are drawn from the farthest distance to the nearest.
type Item = { distance: number; draw: () => void }

const tau = Math.PI * 2
const ringSegments = 160
const keyColor: Vec3 = [1, 0.87, 0.64]
const fillColor: Vec3 = [0.5, 0.62, 0.86]
const specularWhite: Vec3 = [1, 0.95, 0.84]

function transform(m: Float32Array, [x, y, z]: Vec3): Vec3 {
  return [m[0] * x + m[4] * y + m[8] * z + m[12], m[1] * x + m[5] * y + m[9] * z + m[13], m[2] * x + m[6] * y + m[10] * z + m[14]]
}

// Models only rotate and scale uniformly, so the upper 3x3 turns normals once renormalised.
function turn(m: Float32Array, [x, y, z]: Vec3): Vec3 {
  return unit([m[0] * x + m[4] * y + m[8] * z, m[1] * x + m[5] * y + m[9] * z, m[2] * x + m[6] * y + m[10] * z])
}

function dot(a: Vec3, b: Vec3) {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

function unit(v: Vec3): Vec3 {
  const length = Math.hypot(v[0], v[1], v[2]) || 1
  return [v[0] / length, v[1] / length, v[2] / length]
}

function rgb([r, g, b]: Vec3, alpha = 1) {
  const channel = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * 255)
  return `rgba(${channel(r)},${channel(g)},${channel(b)},${Math.min(1, Math.max(0, alpha)).toFixed(3)})`
}

// The WebGL2 solid shader's lighting, evaluated once per flat face in world space.
function shadeFace(normal: Vec3, centre: Vec3, eye: Vec3, slot: MathMaterialSlot): string {
  const { albedo, rim, metal, gloss } = materials[slot]
  const v = unit([eye[0] - centre[0], eye[1] - centre[1], eye[2] - centre[2]])
  const side = dot(normal, v) < 0 ? -1 : 1
  const n: Vec3 = [normal[0] * side, normal[1] * side, normal[2] * side]
  const key = Math.max(dot(n, keyLight), 0)
  const fill = Math.max(dot(n, fillLight), 0)
  const spec = Math.max(dot(n, unit([keyLight[0] + v[0], keyLight[1] + v[1], keyLight[2] + v[2]])), 0) ** gloss
  const fresnel = (1 - Math.abs(dot(n, v))) ** 2.6
  const height = 0.78 + 0.22 * Math.min(1, Math.max(0, (centre[1] - floorY) / 2.4))
  return rgb(albedo.map((channel, index) => {
    const value = channel * (0.16 + 0.8 * key * keyColor[index] + 0.3 * fill * fillColor[index]) * (1 - 0.5 * metal)
      + ((1 - metal) * specularWhite[index] + metal * channel) * spec * (0.6 + 0.8 * metal)
      + rim[index] * fresnel * (0.95 - 0.53 * metal)
      + channel * metal * 0.2 * Math.max(n[1], 0)
    const shaded = value * height
    return shaded / (1 + 0.22 * shaded)
  }) as Vec3)
}

export function createCanvasObservatory(canvas: HTMLCanvasElement): ObservatoryRenderer | null {
  const context = canvas.getContext('2d', { alpha: false })
  if (!context) return null
  const ctx: CanvasRenderingContext2D = context
  const stars: StarPoint[] = buildConstellationField(starCount)
  let fadeLayer: CanvasRenderingContext2D | null | undefined
  let lastFrame: ObservatoryFrame | null = null
  let disposed = false

  function resize() {
    // Every face is a CPU path, so this fallback keeps a smaller pixel budget.
    const ratio = canvasPixelRatio(canvas.clientWidth, canvas.clientHeight, 1.4e6)
    const width = Math.max(1, Math.round(canvas.clientWidth * ratio))
    const height = Math.max(1, Math.round(canvas.clientHeight * ratio))
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    return ratio
  }

  function draw(frame: ObservatoryFrame) {
    if (disposed) return
    const ratio = resize()
    const width = canvas.width / ratio, height = canvas.height / ratio
    const { eye, viewProjection } = observatoryCamera(frame, width / height, canvas.clientWidth || width)
    // Points behind the camera or past the far plane have NDC depth outside (-1, 1).
    const project = (point: Vec3): Projected | null => {
      const p = projectWorldPoint(point, viewProjection, width, height)
      return p.depth > -1 && p.depth < 1 ? p : null
    }
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0)
    ctx.lineCap = 'round'
    ctx.lineJoin = 'round'

    // The sky is exactly --bg; the central aura fades out well inside the canvas.
    ctx.fillStyle = rgb(abyss)
    ctx.fillRect(0, 0, width, height)
    const centre = project([0, 0, 0]) ?? { x: width / 2, y: height / 2 }
    const aura = ctx.createRadialGradient(centre.x, centre.y, 0, centre.x, centre.y, height * 0.42)
    aura.addColorStop(0, rgb(auraGold, 0.16))
    aura.addColorStop(0.45, rgb(auraGold, 0.05))
    aura.addColorStop(1, rgb(auraGold, 0))
    ctx.fillStyle = aura
    ctx.fillRect(0, 0, width, height)

    const starMatrix = constellationModel(frame.time)
    for (const star of stars) {
      const p = project(transform(starMatrix, [star.x, star.y, star.z]))
      if (!p) continue
      const nx = Math.abs(p.x / width * 2 - 1), ny = Math.abs(p.y / height * 2 - 1)
      const border = Math.min(1, Math.max(0, (1 - nx) / 0.28)) * Math.min(1, Math.max(0, (1 - ny) / 0.38))
      if (border <= 0) continue
      const glow = 0.72 + 0.28 * Math.sin(frame.time * 0.6 + star.phase)
      const tint = pearl.map((channel, index) => channel + (engravedGold[index] - channel) * star.gold) as Vec3
      ctx.fillStyle = rgb(tint, 0.5 * glow * border)
      ctx.beginPath()
      ctx.arc(p.x, p.y, Math.max(0.45, star.size * 0.7), 0, tau)
      ctx.fill()
    }

    drawFloor(project, frame.floorPulse, width, height)
    if (frame.opacity > 0) drawSculpture(frame, project, eye, ratio)
  }

  function drawSculpture(frame: ObservatoryFrame, project: (point: Vec3) => Projected | null, eye: Vec3, ratio: number) {
    const mesh = buildMathSpecimen(frame.specimen, 'low')
    const model = sculptureModel(frame)
    const distance = (point: Vec3) => Math.hypot(point[0] - eye[0], point[1] - eye[1], point[2] - eye[2])
    let target = ctx
    if (frame.opacity < 1) {
      // Fade the finished sculpture so its rear faces stay hidden.
      if (fadeLayer === undefined) fadeLayer = document.createElement('canvas').getContext('2d')
      if (fadeLayer) {
        target = fadeLayer
        if (target.canvas.width !== canvas.width) target.canvas.width = canvas.width
        if (target.canvas.height !== canvas.height) target.canvas.height = canvas.height
        target.setTransform(ratio, 0, 0, ratio, 0, 0)
        target.clearRect(0, 0, canvas.width / ratio, canvas.height / ratio)
        target.lineCap = 'round'
        target.lineJoin = 'round'
      } else {
        ctx.globalAlpha = frame.opacity
      }
    }

    // Shade faces and crease edges in one back-to-front order.
    const items: Item[] = []
    for (const face of mesh.canvasFaces) {
      const world = face.verts.map(vertex => transform(model, vertex))
      const points = world.map(project)
      if (points.some(point => !point)) continue
      const middle = world.reduce<Vec3>((sum, p) => [sum[0] + p[0] / world.length, sum[1] + p[1] / world.length, sum[2] + p[2] / world.length], [0, 0, 0])
      const fill = shadeFace(turn(model, face.normal), middle, eye, face.mat)
      items.push({
        distance: distance(middle),
        draw: () => {
          target.fillStyle = fill
          target.strokeStyle = fill
          target.lineWidth = 0.6
          target.beginPath()
          for (const [index, point] of (points as Projected[]).entries()) {
            if (index) target.lineTo(point.x, point.y)
            else target.moveTo(point.x, point.y)
          }
          target.closePath()
          target.fill()
          target.stroke()
        },
      })
    }
    for (const edge of mesh.canvasEdges) {
      const start = transform(model, edge.from), end = transform(model, edge.to)
      const from = project(start), to = project(end)
      if (!from || !to) continue
      const [r, g, b, alpha] = materials[edge.mat].edge
      const stroke = rgb([r, g, b], alpha)
      items.push({
        distance: distance([(start[0] + end[0]) / 2, (start[1] + end[1]) / 2, (start[2] + end[2]) / 2]) - 0.03,
        draw: () => {
          target.strokeStyle = stroke
          target.lineWidth = 1
          target.beginPath()
          target.moveTo(from.x, from.y)
          target.lineTo(to.x, to.y)
          target.stroke()
        },
      })
    }
    items.sort((left, right) => right.distance - left.distance)
    for (const item of items) item.draw()
    if (target !== ctx) {
      ctx.globalAlpha = frame.opacity
      ctx.drawImage(target.canvas, 0, 0, canvas.width / ratio, canvas.height / ratio)
    }
    ctx.globalAlpha = 1
  }

  function drawFloor(project: (point: Vec3) => Projected | null, pulse: number, width: number, height: number) {
    const onFloor = (angle: number, radius: number) => project([Math.cos(angle) * radius, floorY, Math.sin(angle) * radius])
    const ring = (radius: number) => {
      let open = true
      for (let step = 0; step <= ringSegments; step += 1) {
        const p = onFloor(step / ringSegments * tau, radius)
        if (!p) { open = true; continue }
        if (open) ctx.moveTo(p.x, p.y)
        else ctx.lineTo(p.x, p.y)
        open = false
      }
    }
    const ticks = (from: number, every: number, skip: number, inner: number, outer: number) => {
      ctx.beginPath()
      for (let index = from; index < tickCount; index += every) {
        if (skip && index % skip === 0) continue
        const a = onFloor(index / tickCount * tau, inner), b = onFloor(index / tickCount * tau, outer)
        if (!a || !b) continue
        ctx.moveTo(a.x, a.y)
        ctx.lineTo(b.x, b.y)
      }
    }
    const strokeRings = (radii: number[], width: number, colour: string) => {
      ctx.beginPath()
      for (const radius of radii) ring(radius)
      ctx.lineWidth = width
      ctx.strokeStyle = colour
      ctx.stroke()
    }

    // A soft pool of light brightens under the sculpture during the handoff.
    const origin = project([0, floorY, 0])
    const edge = project([floorRadius, floorY, 0])
    if (origin && edge) {
      const reach = Math.max(Math.hypot(edge.x - origin.x, edge.y - origin.y), 1)
      const pool = ctx.createRadialGradient(origin.x, origin.y, 0, origin.x, origin.y, reach * 0.5)
      pool.addColorStop(0, rgb(engravedGold, 0.14 + floorPulseGlow * pulse))
      pool.addColorStop(1, rgb(engravedGold, 0))
      ctx.fillStyle = pool
      ctx.fillRect(0, 0, width, height)
    }

    strokeRings([orbitRings[0], orbitRings[2]], 1, rgb(engravedGold, 0.82))
    strokeRings([orbitRings[1]], 1, rgb(coolSlate, 0.6))
    strokeRings([outerRing], 0.8, rgb(coolSlate, 0.26))
    strokeRings([orbitRings[0] - 0.06, orbitRings[2] - 0.08], 0.6, rgb(engravedGold, 0.3))
    ticks(0, 1, cardinalEvery, orbitRings[2] + 0.05, orbitRings[2] + 0.2)
    ctx.lineWidth = 0.8
    ctx.strokeStyle = rgb(coolSlate, 0.6)
    ctx.stroke()
    ticks(0, cardinalEvery, 0, orbitRings[2] + 0.05, orbitRings[2] + 0.38)
    ctx.lineWidth = 1.2
    ctx.strokeStyle = rgb(engravedGold, 0.88)
    ctx.stroke()
    ticks(0, cardinalEvery, 0, orbitRings[0] + 0.08, orbitRings[2] - 0.12)
    ctx.lineWidth = 0.5
    ctx.strokeStyle = rgb(coolSlate, 0.28)
    ctx.stroke()
  }

  // Resizing clears the canvas; repaint only when the backing size actually changed.
  const observer = new ResizeObserver(() => {
    const { width, height } = canvas
    resize()
    if (lastFrame && (canvas.width !== width || canvas.height !== height)) draw(lastFrame)
  })
  observer.observe(canvas)

  return {
    engine: 'canvas2d',
    renderFrame(frame) {
      lastFrame = frame
      draw(frame)
    },
    dispose() {
      disposed = true
      observer.disconnect()
    },
  }
}
