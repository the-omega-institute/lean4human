import assert from 'node:assert/strict'
import test from 'node:test'
import {
  buildConstellationField,
  buildMathSpecimen,
  getMathSpecimenInfo,
  mat4LookAt,
  mat4Multiply,
  mat4Perspective,
  mat4RotateY,
  mat4Translate,
  mathSpecimenIds,
  mathSpecimens,
  orbitCameraPosition,
  projectWorldPoint,
  sampleSpecimenCycle,
  shuffleSpecimenCycle,
} from './mathModels.ts'

test('Fisher–Yates uses the supplied randomness and returns all four IDs once', () => {
  const values = [0.6, 0.9, 0.1]
  const order = shuffleSpecimenCycle(undefined, () => values.shift()!)
  assert.deepEqual(order, ['arc-cell', 'hopf', 'golden-breath', 'klein'])
  assert.deepEqual(values, [])
  assert.deepEqual(new Set(order), new Set(mathSpecimenIds))
})

test('constant random values cannot repeat the last specimen at a cycle boundary', () => {
  for (const value of [0, 0.5, 0.999999, 1]) {
    for (const last of mathSpecimenIds) {
      const order = shuffleSpecimenCycle(last, () => value)
      assert.equal(order.length, mathSpecimenIds.length)
      assert.deepEqual(new Set(order), new Set(mathSpecimenIds))
      assert.notEqual(order[0], last)
    }
  }
})

test('each slot starts fully visible and keeps its specimen for the hold', () => {
  for (const elapsed of [-10, 0, 8, 13.999]) {
    assert.deepEqual(sampleSpecimenCycle(elapsed), { stepIndex: 0, opacity: 1, scale: 1, floorPulse: 0 })
  }
  assert.deepEqual(sampleSpecimenCycle(15.6 + 8), { stepIndex: 1, opacity: 1, scale: 1, floorPulse: 0 })
  assert.deepEqual(sampleSpecimenCycle(4.25, 2, 0.5), { stepIndex: 1, opacity: 1, scale: 1, floorPulse: 0 })
})

test('each transition fades out, gives the star dial a clear breath, and fades in the next specimen', () => {
  const start = sampleSpecimenCycle(14)
  assert.deepEqual(start, { stepIndex: 0, opacity: 1, scale: 1, floorPulse: 0 })
  const fadeOutAt = (progress: number) => sampleSpecimenCycle(14 + 1.6 * 0.46 * progress)
  const fadeInAt = (progress: number) => sampleSpecimenCycle(14 + 1.6 * (0.54 + 0.46 * progress))
  for (const [progress, eased] of [[0.25, 0.15625], [0.5, 0.5], [0.75, 0.84375]]) {
    const outgoing = fadeOutAt(progress)
    assert.equal(outgoing.stepIndex, 0)
    near(outgoing.opacity, 1 - eased)
    near(outgoing.scale, 1 - 0.08 * eased)
    near(outgoing.floorPulse, Math.sin(progress * Math.PI / 2))

    const incoming = fadeInAt(progress)
    assert.equal(incoming.stepIndex, 1)
    near(incoming.opacity, eased)
    near(incoming.scale, 0.92 + 0.08 * eased)
    near(incoming.floorPulse, Math.cos(progress * Math.PI / 2))
  }
  for (const elapsed of [14.736, 14.8, 14.864]) {
    assert.deepEqual(sampleSpecimenCycle(elapsed), { stepIndex: 1, opacity: 0, scale: 0.92, floorPulse: 1 })
  }
})

test('opacity and floor pulse stay bounded and continuous across successive slot boundaries', () => {
  for (let slot = 1; slot <= 8; slot += 1) {
    const boundary = slot * 15.6
    for (const elapsed of [boundary - 1e-7, boundary, boundary + 1e-7]) {
      const sample = sampleSpecimenCycle(elapsed)
      assert.equal(sample.stepIndex, slot)
      near(sample.opacity, 1)
      near(sample.scale, 1)
      near(sample.floorPulse, 0)
    }
    assert.deepEqual(sampleSpecimenCycle(boundary - 0.8), { stepIndex: slot, opacity: 0, scale: 0.92, floorPulse: 1 })
  }
  for (let tick = 0; tick <= 80_000; tick += 37) {
    const { opacity, floorPulse } = sampleSpecimenCycle(tick / 1000)
    assert.ok(opacity >= 0 && opacity <= 1)
    assert.ok(floorPulse >= 0 && floorPulse <= 1)
  }
})

type Point = readonly [number, number, number]

function near(actual: number, expected: number, tolerance = 1e-6) {
  assert.ok(Math.abs(actual - expected) <= tolerance, `${actual} ≉ ${expected}`)
}

function vectorNear(actual: ArrayLike<number>, expected: ArrayLike<number>) {
  assert.equal(actual.length, expected.length)
  for (let i = 0; i < actual.length; i++) near(actual[i], expected[i])
}

function samePoint(point: Point, expected: Point) {
  return point.every((coordinate, axis) => Math.abs(coordinate - expected[axis]) < 1e-6)
}

function transform(matrix: Float32Array, point: Point) {
  const [x, y, z] = point
  return Array.from({ length: 4 }, (_, i) =>
    matrix[i] * x + matrix[i + 4] * y + matrix[i + 8] * z + matrix[i + 12],
  )
}

function assertMaterial(material: number) {
  assert.ok(Number.isInteger(material) && material >= 0 && material <= 4)
}

function triangleNormal(a: Point, b: Point, c: Point) {
  const [ux, uy, uz] = b.map((value, axis) => value - a[axis])
  const [vx, vy, vz] = c.map((value, axis) => value - a[axis])
  return [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx]
}

test('the four specimen IDs resolve to the expected formulas and book sources', () => {
  assert.deepEqual(mathSpecimenIds, ['hopf', 'arc-cell', 'klein', 'golden-breath'])
  assert.deepEqual(mathSpecimens.map(specimen => specimen.id), mathSpecimenIds)
  assert.deepEqual(mathSpecimens.map(specimen => specimen.formula), ['S³ → S²', 'ℬΩ · S²', 'F₈(u, v)', 'Cl(3,0) · φ'])
  assert.deepEqual(mathSpecimens.map(specimen => specimen.sourceSlug), [
    'taiji-clifford-hopf-hexagram-fractran-sandbox',
    'clifford-monad-tiling-sandbox',
    'taiji-klein-mobius-reflux-sandbox',
    'auric-trivalent-gold-observer-focus-sandbox',
  ])
  for (const specimen of mathSpecimens) {
    assert.equal(specimen.sourceBook, 'quantum-geometry')
    assert.strictEqual(getMathSpecimenInfo(specimen.id), specimen)
    assert.ok([specimen.defaultYaw, specimen.defaultPitch, specimen.orbitSpeed, specimen.verticalOffset].every(Number.isFinite))
  }
})

for (const id of mathSpecimenIds) {
  for (const detail of ['high', 'low'] as const) {
    test(`${id} ${detail} has finite, nondegenerate, matching WebGL and Canvas geometry`, () => {
      const mesh = buildMathSpecimen(id, detail)
      const { vertices, vertexCount, edges, edgeVertexCount, canvasFaces, canvasEdges, boundingRadius } = mesh
      assert.ok(vertices instanceof Float32Array)
      assert.ok(edges instanceof Float32Array)
      assert.equal(vertices.length, 7 * vertexCount)
      assert.equal(edges.length, 4 * edgeVertexCount)
      assert.equal(edgeVertexCount, 2 * canvasEdges.length)
      assert.ok(canvasFaces.length > 0 && canvasEdges.length > 0)
      assert.ok(boundingRadius >= 1.25 && boundingRadius <= 1.55)
      assert.ok(vertices.every(Number.isFinite))
      assert.ok(edges.every(Number.isFinite))
      if (detail === 'high') {
        assert.ok(vertexCount / 3 >= 1200 && vertexCount / 3 <= 2800)
      } else {
        assert.ok(canvasFaces.length >= 180 && canvasFaces.length <= 360)
      }

      let largestRadius = 0
      let vertexOffset = 0
      for (const { verts, normal, mat } of canvasFaces) {
        assert.ok(verts.length === 3 || verts.length === 4)
        near(Math.hypot(...normal), 1, 1e-3)
        assertMaterial(mat)
        for (let i = 1; i < verts.length - 1; i++) {
          const faceNormal = triangleNormal(verts[0], verts[i], verts[i + 1])
          assert.ok(Math.hypot(...faceNormal) > 1e-8)
          assert.ok(faceNormal.reduce((sum, value, axis) => sum + value * normal[axis], 0) > 0)
          for (const point of [verts[0], verts[i], verts[i + 1]]) {
            vectorNear(vertices.subarray(vertexOffset, vertexOffset + 3), point)
            near(Math.hypot(...vertices.subarray(vertexOffset + 3, vertexOffset + 6)), 1, 1e-3)
            assert.equal(vertices[vertexOffset + 6], mat)
            largestRadius = Math.max(largestRadius, Math.hypot(...point))
            vertexOffset += 7
          }
        }
      }
      assert.equal(vertexOffset, vertices.length)

      for (const [i, { from, to, mat }] of canvasEdges.entries()) {
        assertMaterial(mat)
        assert.ok(Math.hypot(...to.map((value, axis) => value - from[axis])) > 1e-8)
        vectorNear(edges.subarray(8 * i, 8 * i + 4), [...from, mat])
        vectorNear(edges.subarray(8 * i + 4, 8 * i + 8), [...to, mat])
        largestRadius = Math.max(largestRadius, Math.hypot(...from), Math.hypot(...to))
      }
      near(largestRadius, boundingRadius)
    })
  }
}

test('each detail is cached and callers cannot alter the shared mesh data', () => {
  for (const id of mathSpecimenIds) {
    const high = buildMathSpecimen(id)
    assert.strictEqual(high, buildMathSpecimen(id, 'high'))
    const low = buildMathSpecimen(id, 'low')
    assert.strictEqual(low, buildMathSpecimen(id, 'low'))
    assert.notStrictEqual(high, low)
    assert.ok(high.vertexCount > low.vertexCount)

    const vertices = high.vertices
    const edges = high.edges
    const firstVertex = vertices[0]
    const firstEdge = edges[0]
    vertices[0] = NaN
    edges[0] = NaN
    assert.equal(high.vertices[0], firstVertex)
    assert.equal(high.edges[0], firstEdge)
    assert.throws(() => { high.canvasFaces[0].verts[0][0] = NaN }, TypeError)
    assert.throws(() => { high.canvasEdges[0].to[0] = NaN }, TypeError)
  }
})

test('the Hopf bevels form three closed bands with gold, emerald and cobalt seams', () => {
  const { canvasFaces, canvasEdges, boundingRadius } = buildMathSpecimen('hopf', 'low')
  const adjacency = new Map<Point, Set<Point>>()
  const orientedEdges = new Set<string>()
  for (const { verts } of canvasFaces) {
    for (const [i, from] of verts.entries()) {
      const to = verts[(i + 1) % verts.length]
      const forward = `${from}|${to}`
      const reverse = `${to}|${from}`
      if (!orientedEdges.delete(reverse)) orientedEdges.add(forward)
      const neighbors = adjacency.get(from) ?? new Set<Point>()
      neighbors.add(to)
      adjacency.set(from, neighbors)
    }
  }
  assert.equal(orientedEdges.size, 0)
  let components = 0
  while (adjacency.size) {
    const pending = [adjacency.keys().next().value!]
    while (pending.length) {
      const point = pending.pop()!
      const neighbors = adjacency.get(point)
      if (!neighbors) continue
      adjacency.delete(point)
      pending.push(...neighbors)
    }
    components++
  }
  assert.equal(components, 3)
  assert.ok([1, 3, 4].every(mat => canvasEdges.some(edge => edge.mat === mat)))
  const scale = boundingRadius / (0.74 * (1 + Math.SQRT2))
  const phase = 2 * Math.PI * 3 / 14
  const latitude = 0.96 - 0.026
  const azimuth = phase + 0.28 - 0.24
  const radius = scale * 0.74 / (1 - Math.cos(latitude) * Math.sin(phase))
  const fiberPoint: Point = [
    radius * Math.sin(latitude) * Math.cos(azimuth),
    radius * Math.cos(latitude) * Math.cos(phase),
    -radius * Math.sin(latitude) * Math.sin(azimuth),
  ]
  assert.ok(canvasFaces.some(({ verts }) => verts.some(point => samePoint(point, fiberPoint))))
  assert.ok(canvasEdges.some(({ from, to, mat }) =>
    mat === 1 && from[1] === 0 && to[1] === 0 && Math.abs(Math.hypot(...from) - scale * 0.74) < 1e-6,
  ))
})

test('each pair of Hopf fiber seams has linking number of magnitude one', () => {
  const { canvasEdges } = buildMathSpecimen('hopf', 'low')
  const nextPoint = new Map(canvasEdges.filter(({ mat }) => mat === 3 || mat === 4).map(({ from, to }) => [from, to]))
  const loops: Point[][] = []
  while (nextPoint.size) {
    const start = nextPoint.keys().next().value!
    const loop: Point[] = []
    let point = start
    do {
      const [x, y, z] = point
      // Use an oblique plane so no seam vertex lies directly on a crossing.
      loop.push([x + 0.17 * y, z + 0.31 * y, y])
      const next = nextPoint.get(point)
      assert.ok(next)
      nextPoint.delete(point)
      point = next
    } while (point !== start)
    loops.push(loop)
  }
  assert.equal(loops.length, 3)

  for (let i = 0; i < loops.length; i++) {
    for (const second of loops.slice(i + 1)) {
      const first = loops[i]
      let signedCrossings = 0
      for (const [j, a] of first.entries()) {
        const aEnd = first[(j + 1) % first.length]
        const ax = aEnd[0] - a[0]
        const ay = aEnd[1] - a[1]
        for (const [k, b] of second.entries()) {
          const bEnd = second[(k + 1) % second.length]
          const bx = bEnd[0] - b[0]
          const by = bEnd[1] - b[1]
          const det = ax * by - ay * bx
          if (Math.abs(det) < 1e-12) continue
          const dx = b[0] - a[0]
          const dy = b[1] - a[1]
          const t = (dx * by - dy * bx) / det
          const u = (dx * ay - dy * ax) / det
          if (t <= 0 || t >= 1 || u <= 0 || u >= 1) continue
          const separation = a[2] + t * (aEnd[2] - a[2]) - b[2] - u * (bEnd[2] - b[2])
          signedCrossings += Math.sign(det * separation)
        }
      }
      assert.equal(Math.abs(signedCrossings) / 2, 1)
    }
  }
})

test('the arc cell has the normalized geodesic corner and a regular gold icosahedral cage', () => {
  const { canvasEdges, canvasFaces, boundingRadius } = buildMathSpecimen('arc-cell', 'low')
  const atRadius = (point: Point, radius: number) => Math.abs(Math.hypot(...point) - radius) < 1e-6
  const cage = canvasEdges.filter(({ from, to }) => atRadius(from, boundingRadius) && atRadius(to, boundingRadius))
  assert.equal(cage.length, 30)
  const degrees = new Map<Point, number>()
  for (const { from, to, mat } of cage) {
    assert.equal(mat, 1)
    near(Math.hypot(...to.map((value, axis) => value - from[axis])), 4 * boundingRadius / Math.sqrt(10 + 2 * Math.sqrt(5)))
    degrees.set(from, (degrees.get(from) ?? 0) + 1)
    degrees.set(to, (degrees.get(to) ?? 0) + 1)
  }
  assert.equal(degrees.size, 12)
  for (const count of degrees.values()) assert.equal(count, 5)
  const radius = boundingRadius / 1.32
  const midpoint: Point = [0, radius / Math.SQRT2, -radius / Math.SQRT2]
  assert.ok(canvasEdges.some(({ from, to }) => samePoint(from, midpoint) || samePoint(to, midpoint)))
  assert.ok(canvasEdges.some(({ from, to, mat }) =>
    mat === 1 && atRadius(from, 0.56 * radius) && atRadius(to, radius),
  ))
  // S2(1/3, 1/3) is the unit direction of (4, 2 + 1/√2, −2 − 1/√2).
  const side = 2 + 1 / Math.SQRT2
  const factor = radius / Math.hypot(4, side, side)
  const capPoint: Point = [4 * factor, side * factor, -side * factor]
  assert.ok(canvasFaces.some(({ verts }) => verts.some(point => samePoint(point, capPoint))))
})

test('the Klein immersion closes by reversing the transverse parameter and its normal', () => {
  const { vertices, canvasEdges, canvasFaces } = buildMathSpecimen('klein', 'high')
  const seamNormals = new Map<string, Point>()
  let flips = 0
  for (let i = 0; i < vertices.length; i += 7) {
    const [x, y, z, nx, ny, nz] = vertices.subarray(i, i + 6)
    if (x <= 0 || z !== 0) continue
    const key = `${x},${y}`
    const original = seamNormals.get(key)
    if (original && nx * original[0] + ny * original[1] + nz * original[2] < -0.999) flips++
    seamNormals.set(key, [nx, ny, nz])
  }
  assert.ok(flips >= 20)
  const goldCore = canvasEdges.find(({ from, to, mat }) => mat === 1 &&
    from[0] > 0 && from[1] === 0 && from[2] === 0 && to[1] === 0 && to[2] > 0)
  assert.ok(goldCore)
  const scale = goldCore.from[0] / 1.15
  assert.ok(canvasEdges.some(({ from, to }) => [from, to].some(([x, y, z]) =>
    Math.abs(x - (1.15 + 0.42) * scale) < 1e-6 && Math.abs(y) < 1e-6 && z === 0,
  )))
  // At (π/4, π/3), the two transverse sine terms both equal √3/2.
  const half = Math.PI / 8
  const lobe = 0.42 * Math.sqrt(3) / 2
  const planar = (1.15 + lobe * (Math.cos(half) - Math.sin(half))) * scale / Math.SQRT2
  const lobePoint: Point = [planar, lobe * (Math.cos(half) + Math.sin(half)) * scale, planar]
  assert.ok(canvasFaces.some(({ verts }) => verts.some(point => samePoint(point, lobePoint))))
})

test('the golden harmonic has the expected radial modulation, Gray cycle and inclined rings', () => {
  const { canvasEdges, canvasFaces, boundingRadius } = buildMathSpecimen('golden-breath', 'low')
  const corners = new Map<Point, number>()
  const litPairs = new Set<string>()
  const cageEdges = canvasEdges.filter(({ from, to }) =>
    Math.abs(Math.hypot(...from) - boundingRadius) < 1e-6 &&
    Math.abs(Math.hypot(...to) - boundingRadius) < 1e-6,
  )
  assert.equal(cageEdges.length, 12)
  const maskOf = ([x, y, z]: Point) => Number(x > 0) + 2 * Number(y > 0) + 4 * Number(z > 0)
  const pairOf = (a: number, b: number) => `${Math.min(a, b)}-${Math.max(a, b)}`
  for (const { from, to, mat } of cageEdges) {
    corners.set(from, (corners.get(from) ?? 0) + 1)
    corners.set(to, (corners.get(to) ?? 0) + 1)
    if (mat === 1) litPairs.add(pairOf(maskOf(from), maskOf(to)))
  }
  assert.equal(corners.size, 8)
  for (const degree of corners.values()) assert.equal(degree, 3)
  const cycle = [0, 1, 3, 2, 6, 7, 5, 4]
  assert.deepEqual(litPairs, new Set(cycle.map((mask, i) => pairOf(mask, cycle[(i + 1) % cycle.length]))))

  const scale = boundingRadius / (1.12 * Math.sqrt(3))
  const theta = 3 * Math.PI / 10
  const azimuth = Math.PI / 4
  const horizontal = Math.sin(theta)
  const y = Math.cos(theta)
  const phi = (1 + Math.sqrt(5)) / 2
  const radius = scale * (1 + 0.16 * (
    horizontal ** 3 * Math.sin(3 * azimuth - 0.8) + y * horizontal * Math.cos(phi * 0.8)
  ))
  const turnedRadius: Point = [radius * horizontal / Math.SQRT2, radius * y, radius * horizontal / Math.SQRT2]
  assert.ok(canvasFaces.some(({ verts }) => verts.some(point => samePoint(point, turnedRadius))))
  const planes: Point[] = []
  for (const { normal, mat } of canvasFaces) {
    if (mat === 1 && !planes.some(plane => samePoint(plane, normal))) planes.push(normal)
  }
  assert.equal(planes.length, 2)
  for (const normal of planes) assert.ok(Math.abs(normal[1]) > 0.1 && Math.abs(normal[1]) < 0.9)
})

test('the seeded constellation is reproducible and lies within the dome', () => {
  const stars = buildConstellationField()
  assert.equal(stars.length, 140)
  assert.deepEqual(stars, buildConstellationField(140))
  assert.deepEqual(buildConstellationField(19), stars.slice(0, 19))
  assert.deepEqual(buildConstellationField(0), [])
  assert.equal(new Set(stars.map(star => star.phase)).size, stars.length)
  for (const { x, y, z, size, gold, phase } of stars) {
    const radius = Math.hypot(x, y, z)
    assert.ok(radius >= 3.8 && radius <= 8.5)
    assert.ok(y >= -0.4 && y <= 4.5)
    assert.ok(Number.isFinite(size) && size > 0)
    assert.ok(gold >= 0 && gold <= 1)
    assert.ok(phase >= 0 && phase < 2 * Math.PI)
  }
})

test('column-major multiplication, translation and right-handed Y rotation compose in order', () => {
  const identity = mat4Translate(0, 0, 0)
  vectorNear(identity, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1])
  const rotate = mat4RotateY(Math.PI / 2)
  const translate = mat4Translate(1, 2, 3)
  vectorNear(transform(rotate, [1, 0, 0]), [0, 0, -1, 1])
  vectorNear(transform(rotate, [0, 1, 0]), [0, 1, 0, 1])
  vectorNear(transform(translate, [3, -2, 1]), [4, 0, 4, 1])
  vectorNear(mat4Multiply(rotate, identity), rotate)
  vectorNear(mat4Multiply(identity, translate), translate)
  vectorNear(mat4Multiply(rotate, mat4RotateY(-Math.PI / 2)), identity)
  vectorNear(transform(mat4Multiply(translate, rotate), [1, 0, 0]), [1, 2, 2, 1])
  vectorNear(transform(mat4Multiply(rotate, translate), [1, 0, 0]), [3, 2, -2, 1])
})

test('look-at maps the eye to the origin and the target to negative camera Z', () => {
  const eye = [3, 4, 7] as const
  const target = [-1, 1, 2] as const
  const view = mat4LookAt(eye, target, [0, 1, 0])
  vectorNear(transform(view, eye), [0, 0, 0, 1])
  vectorNear(transform(view, target), [0, 0, -Math.hypot(4, 3, 5), 1])
  const right = [view[0], view[4], view[8]] as const
  const up = [view[1], view[5], view[9]] as const
  near(Math.hypot(...right), 1)
  near(Math.hypot(...up), 1)
  near(right[0] * up[0] + right[1] * up[1] + right[2] * up[2], 0)

  const poleView = mat4LookAt([0, 4, 0], [0, 0, 0], [0, 1, 0])
  vectorNear(transform(poleView, [0, 0, 0]), [0, 0, -4, 1])
  near(Math.hypot(poleView[0], poleView[4], poleView[8]), 1)
})

test('orbit yaw, pitch and target height use the reference camera convention', () => {
  vectorNear(orbitCameraPosition(0, 0, 4), [0, 0, 4])
  vectorNear(orbitCameraPosition(Math.PI / 2, 0, 4, 2), [4, 2, 0])
  vectorNear(orbitCameraPosition(0, Math.PI / 2, 4, 2), [0, 6, 0])
  const [x, y, z] = orbitCameraPosition(1.2, -0.4, 7, 1)
  near(Math.hypot(x, y - 1, z), 7)
})

test('perspective maps the near and far planes, viewport center and optical shift', () => {
  const width = 800
  const height = 400
  const nearPlane = 1
  const farPlane = 11
  const projection = mat4Perspective(Math.PI / 2, width / height, nearPlane, farPlane)
  const nearPoint = projectWorldPoint([0, 0, -nearPlane], projection, width, height)
  const farPoint = projectWorldPoint([0, 0, -farPlane], projection, width, height)
  near(nearPoint.depth, -1)
  near(farPoint.depth, 1)
  assert.equal(nearPoint.visible, true)
  assert.equal(farPoint.visible, true)

  const view = mat4LookAt([0, 0, 5], [0, 0, 0], [0, 1, 0])
  const viewProjection = mat4Multiply(projection, view)
  const center = projectWorldPoint([0, 0, 0], viewProjection, width, height)
  vectorNear([center.x, center.y], [width / 2, height / 2])
  assert.equal(center.visible, true)
  const upperRight = projectWorldPoint([5, 2.5, 0], viewProjection, width, height)
  vectorNear([upperRight.x, upperRight.y], [600, 100])

  const shiftedProjection = mat4Perspective(Math.PI / 2, width / height, nearPlane, farPlane, 0.25)
  const shifted = projectWorldPoint([0, 0, 0], mat4Multiply(shiftedProjection, view), width, height)
  near(shifted.x, 300)
  near(shifted.y, center.y)
  near(shifted.depth, center.depth)

  for (const point of [[0, 0, 6], [0, 0, 5], [0, 0, 4.5], [0, 0, -7], [20, 0, 0], [0, 9, 0]] as const) {
    assert.equal(projectWorldPoint(point, viewProjection, width, height).visible, false)
  }
})
