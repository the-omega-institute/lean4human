export const mathSpecimenIds = Object.freeze(['hopf', 'arc-cell', 'klein', 'golden-breath'] as const)
export type MathSpecimenId = (typeof mathSpecimenIds)[number]

export function shuffleSpecimenCycle(previousLast?: MathSpecimenId, random: () => number = Math.random): MathSpecimenId[] {
  const order = [...mathSpecimenIds]
  for (let index = order.length - 1; index > 0; index -= 1) {
    const swap = Math.min(index, Math.floor(random() * (index + 1)))
    const specimen = order[index]
    order[index] = order[swap]
    order[swap] = specimen
  }
  if (order[0] === previousLast) {
    const swap = Math.min(order.length - 1, 1 + Math.floor(random() * (order.length - 1)))
    order[0] = order[swap]
    order[swap] = previousLast
  }
  return order
}

export function sampleSpecimenCycle(elapsedSeconds: number, holdSeconds = 14, transitionSeconds = 1.6): {
  stepIndex: number; opacity: number; scale: number; floorPulse: number
} {
  const slot = holdSeconds + transitionSeconds
  if (!Number.isFinite(elapsedSeconds) || elapsedSeconds <= 0 || slot <= 0) {
    return { stepIndex: 0, opacity: 1, scale: 1, floorPulse: 0 }
  }

  const stepIndex = Math.floor(elapsedSeconds / slot)
  // Use the slot's absolute boundaries to avoid rounding a slot start back into the previous transition.
  const transitionStart = stepIndex * slot + holdSeconds
  if (elapsedSeconds < transitionStart || transitionSeconds <= 0) {
    return { stepIndex, opacity: 1, scale: 1, floorPulse: 0 }
  }

  const fadeDuration = 0.46 * transitionSeconds
  const fadeInStart = transitionStart + 0.54 * transitionSeconds
  if (elapsedSeconds < transitionStart + fadeDuration) {
    const u = Math.min(1, (elapsedSeconds - transitionStart) / fadeDuration)
    const eased = u * u * (3 - 2 * u)
    return { stepIndex, opacity: 1 - eased, scale: 1 - 0.08 * eased, floorPulse: Math.sin(u * Math.PI * 0.5) }
  }
  if (elapsedSeconds < fadeInStart) {
    return { stepIndex: stepIndex + 1, opacity: 0, scale: 0.92, floorPulse: 1 }
  }
  const u = Math.min(1, (elapsedSeconds - fadeInStart) / fadeDuration)
  const eased = u * u * (3 - 2 * u)
  return { stepIndex: stepIndex + 1, opacity: eased, scale: 0.92 + 0.08 * eased, floorPulse: Math.cos(u * Math.PI * 0.5) }
}

/**
 * Material slots for Archival Obsidian & Engraved Gold rendering.
 * 0 = Deep Obsidian Glass
 * 1 = Burnished Engraved Gold
 * 2 = Slate Quartz Crystal
 * 3 = Proof Emerald Rim
 * 4 = Disproof Cobalt Rim
 */
export type MathMaterialSlot = 0 | 1 | 2 | 3 | 4

export type MathSpecimenInfo = {
  id: MathSpecimenId
  formula: string
  sourceBook: string
  sourceSlug: string
  defaultYaw: number
  defaultPitch: number
  orbitSpeed: number
  verticalOffset: number
}

export type MathTriangleMesh = {
  /** Interleaved float32 [x, y, z, nx, ny, nz, mat] per vertex. */
  vertices: Float32Array
  vertexCount: number
  /** Interleaved line endpoints [x, y, z, mat] per vertex, two vertices per segment. */
  edges: Float32Array
  edgeVertexCount: number
  /** Compact quad and triangle faces for Canvas2D depth sorting. */
  canvasFaces: {
    verts: [number, number, number][]
    normal: [number, number, number]
    mat: MathMaterialSlot
  }[]
  /** Compact line segments for Canvas2D crease and wireframe overlays. */
  canvasEdges: {
    from: [number, number, number]
    to: [number, number, number]
    mat: MathMaterialSlot
  }[]
  boundingRadius: number
}

export type StarPoint = {
  x: number
  y: number
  z: number
  size: number
  gold: number
  phase: number
}

export const mathSpecimens: readonly MathSpecimenInfo[] = Object.freeze([
  Object.freeze({
    id: 'hopf',
    formula: 'S³ → S²',
    sourceBook: 'quantum-geometry',
    sourceSlug: 'taiji-clifford-hopf-hexagram-fractran-sandbox',
    defaultYaw: 0.65,
    defaultPitch: 0.34,
    orbitSpeed: 0.19,
    verticalOffset: 0,
  }),
  Object.freeze({
    id: 'arc-cell',
    formula: 'ℬΩ · S²',
    sourceBook: 'quantum-geometry',
    sourceSlug: 'clifford-monad-tiling-sandbox',
    defaultYaw: 1.26,
    defaultPitch: 0.31,
    orbitSpeed: 0.14,
    verticalOffset: 0,
  }),
  Object.freeze({
    id: 'klein',
    formula: 'F₈(u, v)',
    sourceBook: 'quantum-geometry',
    sourceSlug: 'taiji-klein-mobius-reflux-sandbox',
    defaultYaw: -0.61,
    defaultPitch: 0.42,
    orbitSpeed: 0.17,
    verticalOffset: 0,
  }),
  Object.freeze({
    id: 'golden-breath',
    formula: 'Cl(3,0) · φ',
    sourceBook: 'quantum-geometry',
    sourceSlug: 'auric-trivalent-gold-observer-focus-sandbox',
    defaultYaw: 0.57,
    defaultPitch: 0.29,
    orbitSpeed: 0.12,
    verticalOffset: 0,
  }),
])

export function getMathSpecimenInfo(id: MathSpecimenId): MathSpecimenInfo {
  return mathSpecimens[mathSpecimenIds.indexOf(id)]
}

type Vec3 = [number, number, number]
type Point = Readonly<Vec3>
type Face = { verts: Vec3[]; mat: MathMaterialSlot; smoothNormals?: Vec3[] }
type Edge = MathTriangleMesh['canvasEdges'][number]
type Geometry = { faces: Face[]; edges: Edge[] }

const TAU = 2 * Math.PI
const PHI = (1 + Math.sqrt(5)) / 2
const BOUNDING_RADIUS = 1.45

function dot(a: Point, b: Point): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

function cross(a: Point, b: Point): Vec3 {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ]
}

function add(a: Point, b: Point): Vec3 {
  return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

function subtract(a: Point, b: Point): Vec3 {
  return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

function scale(point: Point, factor: number): Vec3 {
  return [point[0] * factor, point[1] * factor, point[2] * factor]
}

function unit(point: Point): Vec3 {
  return scale(point, 1 / Math.sqrt(dot(point, point)))
}

function circleSamples(steps: number, sample: (angle: number) => Vec3): Vec3[] {
  return Array.from({ length: steps }, (_, i) => sample(TAU * i / steps))
}

function addLoop(edges: Edge[], points: Vec3[], mat: MathMaterialSlot) {
  for (let i = 0; i < points.length; i++) {
    edges.push({ from: points[i], to: points[(i + 1) % points.length], mat })
  }
}

function buildHopf(high: boolean): Geometry {
  const faces: Face[] = []
  const edges: Edge[] = []
  const steps = high ? 36 : 14
  const profile = [
    [-1, -0.026], [-0.82, -0.06], [0.82, -0.06], [1, -0.026],
    [1, 0.022], [0.82, 0.048], [-0.82, 0.048], [-1, 0.022],
  ]
  const chartScale = 0.74

  for (let fiber = 0; fiber < 3; fiber++) {
    const longitude = 0.28 + TAU * fiber / 3
    const finishes: MathMaterialSlot[] = fiber === 1
      ? [1, 2, 1, 0, 1, 0, 1, 2]
      : [1, 0, 1, 2, 1, 2, 1, 0]
    // Right multiplication by the fiber phase rotates both complex coordinates
    // of S³. The book's stereographic chart divides by one minus the pole coordinate.
    const sections = Array.from({ length: steps }, (_, i) => {
      const phase = TAU * i / steps
      const cosPhase = Math.cos(phase)
      const sinPhase = Math.sin(phase)
      return profile.map(([offset, wall]): Vec3 => {
        const latitude = 0.96 + wall
        const radius = chartScale / (1 - Math.cos(latitude) * sinPhase)
        const azimuth = phase + longitude + 0.24 * offset
        const waist = radius * Math.sin(latitude)
        return [waist * Math.cos(azimuth), radius * Math.cos(latitude) * cosPhase, -waist * Math.sin(azimuth)]
      })
    })

    // Profile corners trace the sharp bevel creases. One skin seam carries the colored inlay.
    const creases: MathMaterialSlot[] = [1, 2, 2, 1, 1, fiber === 1 ? 4 : 3, 2, 1]
    for (let i = 0; i < steps; i++) {
      const current = sections[i]
      const next = sections[(i + 1) % steps]
      for (let j = 0; j < profile.length; j++) {
        const k = (j + 1) % profile.length
        faces.push({ verts: [current[j], next[j], next[k], current[k]], mat: finishes[j] })
        edges.push({ from: current[j], to: next[j], mat: creases[j] })
      }
    }
  }

  const ringSteps = high ? 72 : 36
  // C₊ and a section of the Clifford torus with (ρ − √2)² + y² = 1 in chart units.
  addLoop(edges, circleSamples(ringSteps, phase =>
    [chartScale * Math.cos(phase), 0, -chartScale * Math.sin(phase)],
  ), 1)
  const meridianAzimuth = -0.4
  addLoop(edges, circleSamples(ringSteps, phase => {
    const rho = chartScale * (Math.SQRT2 + Math.cos(phase))
    return [rho * Math.cos(meridianAzimuth), chartScale * Math.sin(phase), -rho * Math.sin(meridianAzimuth)]
  }), 1)
  return { faces, edges }
}

function buildArcCell(high: boolean): Geometry {
  const faces: Face[] = []
  const edges: Edge[] = []
  const steps = high ? 18 : 9
  const innerRadius = 0.56
  // The right-angle station of monadAt, with the book's z-up chart rotated to y-up.
  const a: Vec3 = [1, 0, 0]
  const b: Vec3 = [0, 0, -1]
  const c: Vec3 = [0, 1, 0]
  const mid = unit(add(b, c))
  const cap = (s: number, t: number) => unit(add(
    add(scale(a, (1 - s) * (1 - t)), scale(b, s * (1 - t))),
    add(scale(mid, s * t), scale(c, (1 - s) * t)),
  ))
  const outer = Array.from({ length: steps + 1 }, (_, i) =>
    Array.from({ length: steps + 1 }, (_, j) => cap(i / steps, j / steps)),
  )
  const inner = outer.map(row => row.map(point => scale(point, innerRadius)))
  const cellSteps = steps / 3
  for (let i = 0; i < steps; i++) {
    for (let j = 0; j < steps; j++) {
      const alternate = (Math.floor(i / cellSteps) + Math.floor(j / cellSteps)) % 2 === 0
      faces.push(
        { verts: [outer[i][j], outer[i + 1][j], outer[i + 1][j + 1], outer[i][j + 1]], mat: alternate ? 0 : 2 },
        { verts: [inner[i][j], inner[i][j + 1], inner[i + 1][j + 1], inner[i + 1][j]], mat: alternate ? 2 : 0 },
      )
    }
  }

  // Close the boundary of the book's three radial layers over the geodesic cap.
  const boundary = (grid: Vec3[][]) => [
    ...grid.slice(0, steps).map(row => row[0]),
    ...grid[steps].slice(0, steps),
    ...grid.slice(1).reverse().map(row => row[steps]),
    ...grid[0].slice(1).reverse(),
  ]
  const outerRim = boundary(outer)
  const innerRim = boundary(inner)
  const layers = [innerRim, ...[1, 2].map(layer =>
    outerRim.map(point => scale(point, innerRadius + (1 - innerRadius) * layer / 3)),
  ), outerRim]
  for (let layer = 0; layer < 3; layer++) {
    for (let i = 0; i < outerRim.length; i++) {
      const j = (i + 1) % outerRim.length
      const mat = (layer + Math.floor(i / cellSteps)) % 2 === 0 ? 2 : 0
      faces.push({ verts: [layers[layer][i], layers[layer][j], layers[layer + 1][j], layers[layer + 1][i]], mat })
    }
  }
  addLoop(edges, innerRim, 1)
  addLoop(edges, outerRim, 1)
  for (let i = 0; i < outerRim.length; i += steps) {
    edges.push({ from: innerRim[i], to: outerRim[i], mat: 1 })
  }
  for (let i = cellSteps; i < steps; i += cellSteps) {
    for (let j = 0; j < steps; j++) {
      edges.push(
        { from: outer[i][j], to: outer[i][j + 1], mat: 2 },
        { from: outer[j][i], to: outer[j + 1][i], mat: 2 },
      )
    }
  }
  const axis = cap(0.5, 0.5)
  const spinePoints = [0.48, innerRadius, 1, 1.07].map(radius => scale(axis, radius))
  for (let i = 1; i < spinePoints.length; i++) {
    edges.push({ from: spinePoints[i - 1], to: spinePoints[i], mat: 1 })
  }

  // Regular icosahedron from the station's three golden rectangles.
  const corners = ([
    [-1, PHI, 0], [1, PHI, 0], [-1, -PHI, 0], [1, -PHI, 0],
    [0, -1, PHI], [0, 1, PHI], [0, -1, -PHI], [0, 1, -PHI],
    [PHI, 0, -1], [PHI, 0, 1], [-PHI, 0, -1], [-PHI, 0, 1],
  ] as Vec3[]).map(point => scale(point, 1.32 / Math.hypot(1, PHI)))
  const triangles = [
    [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
    [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
    [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
    [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
  ]
  for (const triangle of triangles) {
    for (let i = 0; i < 3; i++) {
      const index = triangle[i]
      const next = triangle[(i + 1) % 3]
      const point = corners[index]
      if (index < next) edges.push({ from: point, to: corners[next], mat: 1 })
      const tip = add(point, scale(subtract(corners[next], point), 0.15))
      const heel = add(point, scale(subtract(corners[triangle[(i + 2) % 3]], point), 0.15))
      faces.push({ verts: [point, tip, heel], mat: index % 2 === 0 ? 3 : 4 })
    }
  }
  return { faces, edges }
}

function buildKlein(high: boolean): Geometry {
  const faces: Face[] = []
  const edges: Edge[] = []
  const uSteps = high ? 40 : 24
  const vSteps = high ? 24 : 12
  const ribbon = 0.06
  // The extra samples supply two narrow panels on either side of the Möbius core.
  const transverse = [0, ribbon, ...Array.from({ length: vSteps - 1 }, (_, j) => TAU * (j + 1) / vSteps), TAU - ribbon]
  const width = transverse.length
  const profile = transverse.map(v => ({
    sinV: Math.sin(v), sin2V: Math.sin(2 * v), cosV: Math.cos(v), cos2V: Math.cos(2 * v),
  }))
  const rows = Array.from({ length: uSteps }, (_, i) => {
    const u = TAU * i / uSteps
    const cosU = Math.cos(u)
    const sinU = Math.sin(u)
    const cosHalf = Math.cos(u / 2)
    const sinHalf = Math.sin(u / 2)
    return profile.map(({ sinV, sin2V, cosV, cos2V }) => {
      const r = 0.42 * (cosHalf * sinV - sinHalf * sin2V)
      const y = 0.42 * (sinHalf * sinV + cosHalf * sin2V)
      const radial = 1.15 + r
      const point: Vec3 = [radial * cosU, y, radial * sinU]
      // Analytic tangents of F₈ in the y-up chart.
      const drdv = 0.42 * (cosHalf * cosV - 2 * sinHalf * cos2V)
      const dydv = 0.42 * (sinHalf * cosV + 2 * cosHalf * cos2V)
      const du: Vec3 = [-0.5 * y * cosU - radial * sinU, 0.5 * r, -0.5 * y * sinU + radial * cosU]
      const dv: Vec3 = [drdv * cosU, dydv, drdv * sinU]
      return { point, normal: unit(cross(du, dv)) }
    })
  })
  // F₈(2π, v) = F₈(0, −v). The normal reverses across this identification.
  const seam = profile.map((_, j) => {
    const { point, normal } = rows[0][(width - j) % width]
    return { point, normal: scale(normal, -1) }
  })
  for (let i = 0; i < uSteps; i++) {
    const current = rows[i]
    const next = rows[i + 1] ?? seam
    const skin = Math.floor(8 * i / uSteps) % 2 === 0 ? 0 : 2
    for (let j = 0; j < width; j++) {
      const k = (j + 1) % width
      const a = current[j]
      const b = next[j]
      const c = next[k]
      const d = current[k]
      faces.push({
        verts: [a.point, b.point, c.point, d.point],
        smoothNormals: [a.normal, b.normal, c.normal, d.normal],
        mat: j === 0 || k === 0 ? 1 : skin,
      })
    }
    edges.push(
      { from: current[0].point, to: next[0].point, mat: 1 },
      { from: current[1].point, to: next[1].point, mat: 1 },
      { from: current[width - 1].point, to: next[width - 1].point, mat: 1 },
    )
    for (const fraction of [1 / 6, 1 / 4, 3 / 4, 5 / 6]) {
      const j = Math.round(vSteps * fraction) + 1
      edges.push({ from: current[j].point, to: next[j].point, mat: fraction === 1 / 4 || fraction === 3 / 4 ? 4 : 1 })
    }
    if (i % (uSteps / 8) === 0) addLoop(edges, current.map(sample => sample.point), 1)
  }
  return { faces, edges }
}

function buildGoldenBreath(high: boolean): Geometry {
  const faces: Face[] = []
  const edges: Edge[] = []
  const sectors = high ? 42 : 24
  const latitudes = high ? 18 : 10
  // One phase of the y-up breathing basis from the station's noumenon-breath preset.
  const phase = 0.8
  const cosPhase = Math.cos(phase)
  const sinPhase = Math.sin(phase)
  const cosGoldenPhase = Math.cos(PHI * phase)
  const north: Vec3 = [0, 1, 0]
  const south: Vec3 = [0, -1, 0]
  const rows = Array.from({ length: latitudes - 1 }, (_, i) => {
    const theta = Math.PI * (i + 1) / latitudes
    const horizontal = Math.sin(theta)
    const y = Math.cos(theta)
    return circleSamples(sectors, azimuth => {
      const x = horizontal * Math.cos(azimuth)
      const z = horizontal * Math.sin(azimuth)
      const f = 1 + 0.16 * (
        z * (3 * x * x - z * z) * cosPhase - x * (x * x - 3 * z * z) * sinPhase
        + y * Math.hypot(x, z) * cosGoldenPhase
      )
      return [f * x, f * y, f * z]
    })
  })
  const last = rows[rows.length - 1]
  for (let j = 0; j < sectors; j++) {
    const k = (j + 1) % sectors
    const mat = Math.sin(3 * TAU * (j + 0.5) / sectors - phase) > 0.25 ? 2 : 0
    faces.push({ verts: [north, rows[0][k], rows[0][j]], mat })
    for (let i = 1; i < rows.length; i++) {
      const upper = rows[i - 1]
      const lower = rows[i]
      faces.push({ verts: [upper[j], upper[k], lower[k], lower[j]], mat })
    }
    faces.push({ verts: [last[j], last[k], south], mat })
  }

  // Multiplication by an orthogonal Cl(3,0) generator toggles its bit.
  const corners = Array.from({ length: 8 }, (_, mask): Vec3 => [
    mask & 1 ? 1.12 : -1.12,
    mask & 2 ? 1.12 : -1.12,
    mask & 4 ? 1.12 : -1.12,
  ])
  const grayOrder = corners.map((_, n) => n ^ (n >> 1))
  addLoop(edges, grayOrder.map(mask => corners[mask]), 1)
  for (let mask = 0; mask < corners.length; mask++) {
    for (const bit of [1, 2, 4]) {
      if (mask & bit) continue
      const to = mask ^ bit
      const distance = Math.abs(grayOrder.indexOf(mask) - grayOrder.indexOf(to))
      if (distance !== 1 && distance !== 7) edges.push({ from: corners[mask], to: corners[to], mat: 2 })
    }
  }

  const ringSteps = high ? 60 : 30
  const rings = [
    { azimuth: 0.28, tilt: 0.36, radius: 1.23 },
    { azimuth: 1.46, tilt: -0.49, radius: 1.31 },
  ]
  for (const { azimuth, tilt, radius } of rings) {
    const right: Vec3 = [Math.cos(azimuth), 0, Math.sin(azimuth)]
    const tall: Vec3 = [-Math.sin(azimuth) * Math.sin(tilt), Math.cos(tilt), Math.cos(azimuth) * Math.sin(tilt)]
    const directions = circleSamples(ringSteps, angle => add(scale(right, Math.cos(angle)), scale(tall, Math.sin(angle))))
    const outer = directions.map(point => scale(point, radius))
    const inner = directions.map(point => scale(point, radius - 0.026))
    for (let i = 0; i < ringSteps; i++) {
      const j = (i + 1) % ringSteps
      faces.push({ verts: [inner[i], outer[i], outer[j], inner[j]], mat: 1 })
      if (i % (ringSteps / 15) === 0) edges.push({ from: inner[i], to: outer[i], mat: 2 })
    }
    addLoop(edges, outer, 1)
  }
  return { faces, edges }
}

const builders = {
  hopf: buildHopf,
  'arc-cell': buildArcCell,
  klein: buildKlein,
  'golden-breath': buildGoldenBreath,
}
const meshCache = new Map<string, MathTriangleMesh>()

function writeVertex(buffer: Float32Array, offset: number, point: Point, normal: Point, mat: MathMaterialSlot) {
  buffer[offset] = point[0]
  buffer[offset + 1] = point[1]
  buffer[offset + 2] = point[2]
  buffer[offset + 3] = normal[0]
  buffer[offset + 4] = normal[1]
  buffer[offset + 5] = normal[2]
  buffer[offset + 6] = mat
}

function packMesh({ faces, edges: canvasEdges }: Geometry): MathTriangleMesh {
  const points = new Set<Vec3>()
  let vertexCount = 0
  for (const { verts } of faces) {
    vertexCount += 3 * (verts.length - 2)
    for (const point of verts) points.add(point)
  }
  for (const { from, to } of canvasEdges) {
    points.add(from)
    points.add(to)
  }
  let radiusSquared = 0
  for (const point of points) radiusSquared = Math.max(radiusSquared, dot(point, point))
  const factor = BOUNDING_RADIUS / Math.sqrt(radiusSquared)
  for (const point of points) {
    point[0] *= factor
    point[1] *= factor
    point[2] *= factor
    Object.freeze(point)
  }

  const vertices = new Float32Array(vertexCount * 7)
  let offset = 0
  const canvasFaces = faces.map(({ verts, mat, smoothNormals }) => {
    const diagonal = subtract(verts[2], verts[0])
    const firstNormal = cross(subtract(verts[1], verts[0]), diagonal)
    const normal = unit(verts.length === 3 ? firstNormal : add(firstNormal, cross(diagonal, subtract(verts[3], verts[0]))))
    const normals = smoothNormals ?? [normal, normal, normal, normal]
    for (let i = 1; i < verts.length - 1; i++) {
      writeVertex(vertices, offset, verts[0], normals[0], mat)
      writeVertex(vertices, offset + 7, verts[i], normals[i], mat)
      writeVertex(vertices, offset + 14, verts[i + 1], normals[i + 1], mat)
      offset += 21
    }
    Object.freeze(verts)
    Object.freeze(normal)
    return Object.freeze({ verts, normal, mat })
  })
  const edgeVertexCount = 2 * canvasEdges.length
  const edges = new Float32Array(edgeVertexCount * 4)
  for (let i = 0; i < canvasEdges.length; i++) {
    const edge = canvasEdges[i]
    const { from, to, mat } = edge
    edges.set(from, 8 * i)
    edges[8 * i + 3] = mat
    edges.set(to, 8 * i + 4)
    edges[8 * i + 7] = mat
    Object.freeze(edge)
  }
  Object.freeze(canvasFaces)
  Object.freeze(canvasEdges)
  return Object.freeze({
    // A writable Float32Array snapshot can go straight to WebGL without exposing the cached buffer.
    get vertices() { return vertices.slice() },
    vertexCount,
    get edges() { return edges.slice() },
    edgeVertexCount,
    canvasFaces,
    canvasEdges,
    boundingRadius: BOUNDING_RADIUS,
  })
}

export function buildMathSpecimen(id: MathSpecimenId, detail: 'high' | 'low' = 'high'): MathTriangleMesh {
  const key = `${id}:${detail}`
  const cached = meshCache.get(key)
  if (cached) return cached
  const mesh = packMesh(builders[id](detail === 'high'))
  meshCache.set(key, mesh)
  return mesh
}

export function buildConstellationField(count = 140): StarPoint[] {
  let state = 0x9e3779b9
  const next = () => {
    state = (Math.imul(1664525, state) + 1013904223) >>> 0
    return state / 0x100000000
  }
  return Array.from({ length: count }, () => {
    const azimuth = TAU * next()
    const y = -0.4 + 4.9 * next()
    const outer = Math.sqrt(8.5 ** 2 - y * y)
    const radius = 3.8 + (outer - 3.8) * next()
    return {
      x: radius * Math.cos(azimuth),
      y,
      z: radius * Math.sin(azimuth),
      size: 0.55 + 1.2 * next(),
      gold: next() ** 2,
      phase: TAU * next(),
    }
  })
}

/** Column-major OpenGL perspective. A positive frustum shift moves the optical center left. */
export function mat4Perspective(fovyRad: number, aspect: number, near: number, far: number, ndcShiftX = 0): Float32Array {
  const focal = 1 / Math.tan(fovyRad / 2)
  const inverseRange = 1 / (near - far)
  return new Float32Array([
    focal / aspect, 0, 0, 0,
    0, focal, 0, 0,
    ndcShiftX, 0, (far + near) * inverseRange, -1,
    0, 0, 2 * far * near * inverseRange, 0,
  ])
}

export function mat4LookAt(eye: Point, target: Point, up: Point): Float32Array {
  const offset = subtract(eye, target)
  const back: Vec3 = dot(offset, offset) > 0 ? unit(offset) : [0, 0, 1]
  let right = cross(up, back)
  if (dot(right, right) < 1e-24) {
    // The up vector becomes parallel at the orbit poles.
    right = cross(Math.abs(back[1]) > 0.9 ? [0, 0, 1] : [0, 1, 0], back)
  }
  right = unit(right)
  const above = cross(back, right)
  return new Float32Array([
    right[0], above[0], back[0], 0,
    right[1], above[1], back[1], 0,
    right[2], above[2], back[2], 0,
    -dot(right, eye), -dot(above, eye), -dot(back, eye), 1,
  ])
}

/** Column-major a × b. A column vector is transformed by b first. */
export function mat4Multiply(a: Float32Array, b: Float32Array): Float32Array {
  const out = new Float32Array(16)
  for (let column = 0; column < 16; column += 4) {
    for (let row = 0; row < 4; row++) {
      out[column + row] = a[row] * b[column] + a[row + 4] * b[column + 1]
        + a[row + 8] * b[column + 2] + a[row + 12] * b[column + 3]
    }
  }
  return out
}

export function mat4RotateY(angleRad: number): Float32Array {
  const cos = Math.cos(angleRad)
  const sin = Math.sin(angleRad)
  return new Float32Array([cos, 0, -sin, 0, 0, 1, 0, 0, sin, 0, cos, 0, 0, 0, 0, 1])
}

export function mat4Translate(x: number, y: number, z: number): Float32Array {
  return new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1])
}

export function orbitCameraPosition(yaw: number, pitch: number, distance: number, targetY = 0): Vec3 {
  const horizontal = distance * Math.cos(pitch)
  return [horizontal * Math.sin(yaw), targetY + distance * Math.sin(pitch), horizontal * Math.cos(yaw)]
}

/** Converts to top-left viewport pixels. Depth is NDC Z in the visible frustum. */
export function projectWorldPoint(
  point: Point,
  viewProj: Float32Array,
  width: number,
  height: number,
): { x: number; y: number; depth: number; visible: boolean } {
  const [x, y, z] = point
  const w = viewProj[3] * x + viewProj[7] * y + viewProj[11] * z + viewProj[15]
  if (w === 0) return { x: width / 2, y: height / 2, depth: 1, visible: false }
  const ndcX = (viewProj[0] * x + viewProj[4] * y + viewProj[8] * z + viewProj[12]) / w
  const ndcY = (viewProj[1] * x + viewProj[5] * y + viewProj[9] * z + viewProj[13]) / w
  const depth = (viewProj[2] * x + viewProj[6] * y + viewProj[10] * z + viewProj[14]) / w
  const clipLimit = 1 + 1e-6 // Allow Float32 rounding at the clip planes.
  return {
    x: (1 + ndcX) * width / 2,
    y: (1 - ndcY) * height / 2,
    depth,
    visible: w > 0 && Math.abs(ndcX) <= clipLimit && Math.abs(ndcY) <= clipLimit && Math.abs(depth) <= clipLimit,
  }
}
