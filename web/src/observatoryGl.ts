// WebGL2 renderer for the 3D mathematical observatory: an obsidian sky dome,
// a reflective astrolabe floor, the specimen as obsidian-glass and gold solids
// with crisp crease edges, and a slow proof constellation. Returns null when
// WebGL2 or a shader is unavailable so the caller can switch to Canvas2D.
import {
  buildConstellationField,
  buildMathSpecimen,
  getMathSpecimenInfo,
  mat4LookAt,
  mat4Multiply,
  mat4Perspective,
  mat4RotateY,
  mat4Translate,
  orbitCameraPosition,
  projectWorldPoint,
} from './mathModels'
import type { MathMaterialSlot, MathSpecimenId, MathTriangleMesh, StarPoint } from './mathModels'

export type Vec3 = [number, number, number]

// One moment of the scene. The component owns time and the orbit; angles are radians.
export type ObservatoryFrame = { time: number; yaw: number; pitch: number }

export type ObservatoryRenderer = {
  readonly engine: 'webgl2' | 'canvas2d'
  setSpecimen(id: MathSpecimenId): void
  renderFrame(frame: ObservatoryFrame): void
  dispose(): void
}

// Scene constants shared with observatoryCanvas.ts so both paths draw the same observatory.
export const floorY = -1.35
export const floorRadius = 2.9
export const orbitRings: Vec3 = [1.15, 1.75, 2.35]
export const tickCount = 72
export const cardinalEvery = 6
export const starCount = 220
export const keyLight: Vec3 = normalize([-0.48, 0.82, 0.42])
export const fillLight: Vec3 = normalize([0.62, 0.22, -0.75])
export const engravedGold: Vec3 = [0.906, 0.761, 0.471]
export const auraGold: Vec3 = [0.831, 0.635, 0.298]
export const coolSlate: Vec3 = [0.48, 0.54, 0.64]
export const pearl: Vec3 = [0.9, 0.92, 0.96]
export const abyss: Vec3 = [0.043, 0.047, 0.059]

export type SurfaceMaterial = { albedo: Vec3; rim: Vec3; metal: number; gloss: number; edge: [number, number, number, number] }
export const materials: Record<MathMaterialSlot, SurfaceMaterial> = {
  0: { albedo: [0.11, 0.13, 0.17], rim: [0.91, 0.72, 0.40], metal: 0, gloss: 96, edge: [0.72, 0.76, 0.83, 0.34] },
  1: { albedo: [0.91, 0.76, 0.47], rim: [1.0, 0.90, 0.66], metal: 1, gloss: 42, edge: [0.906, 0.761, 0.471, 0.9] },
  2: { albedo: [0.24, 0.29, 0.38], rim: [0.93, 0.86, 0.70], metal: 0.2, gloss: 72, edge: [0.76, 0.80, 0.87, 0.42] },
  3: { albedo: [0.42, 0.83, 0.63], rim: [0.66, 0.95, 0.80], metal: 0.15, gloss: 56, edge: [0.42, 0.83, 0.63, 0.82] },
  4: { albedo: [0.50, 0.73, 0.98], rim: [0.72, 0.85, 1.0], metal: 0.15, gloss: 56, edge: [0.50, 0.73, 0.98, 0.82] },
}
const materialSlots = [0, 1, 2, 3, 4] as const

// Frames the 1.45-radius specimen below the HUD with the inner rings of the floor under it.
const cameraTarget: Vec3 = [0, -0.1, 0]
const cameraDistance = 7.2
const fieldOfView = 36 * Math.PI / 180

function normalize([x, y, z]: Vec3): Vec3 {
  const length = Math.hypot(x, y, z) || 1
  return [x / length, y / length, z / length]
}

export function clampedPixelRatio() {
  return Math.min(window.devicePixelRatio || 1, 2)
}

export function observatoryCamera(frame: ObservatoryFrame, aspect: number) {
  const eye = orbitCameraPosition(frame.yaw, frame.pitch, cameraDistance, cameraTarget[1])
  const view = mat4LookAt(eye, cameraTarget, [0, 1, 0])
  const projection = mat4Perspective(fieldOfView, aspect, 0.1, 60)
  return { eye, viewProjection: mat4Multiply(projection, view) }
}

// The sculpture levitates a few centimetres; the constellation turns against the orbit.
export function sculptureModel(specimen: MathSpecimenId, time: number) {
  return mat4Translate(0, getMathSpecimenInfo(specimen).verticalOffset + 0.05 * Math.sin(time * 0.9), 0)
}

export function constellationModel(time: number) {
  return mat4RotateY(-time * 0.018)
}

// Reflection about the floor plane y = floorY, applied after the sculpture model.
const floorMirror = new Float32Array([1, 0, 0, 0, 0, -1, 0, 0, 0, 0, 1, 0, 0, 2 * floorY, 0, 1])

// Triangle winding against the stored normals: +1 when counter-clockwise faces
// carry the normal, so gl_FrontFacing picks the lit side whichever way the kernel winds.
function meshFacing(mesh: MathTriangleMesh) {
  const v = mesh.vertices
  let score = 0
  for (let triangle = 0; triangle + 2 < mesh.vertexCount; triangle += 3) {
    const a = triangle * 7, b = a + 7, c = b + 7
    const ux = v[b] - v[a], uy = v[b + 1] - v[a + 1], uz = v[b + 2] - v[a + 2]
    const wx = v[c] - v[a], wy = v[c + 1] - v[a + 1], wz = v[c + 2] - v[a + 2]
    const nx = uy * wz - uz * wy, ny = uz * wx - ux * wz, nz = ux * wy - uy * wx
    score += Math.sign(nx * (v[a + 3] + v[b + 3] + v[c + 3]) + ny * (v[a + 4] + v[b + 4] + v[c + 4]) + nz * (v[a + 5] + v[b + 5] + v[c + 5]))
  }
  return score < 0 ? -1 : 1
}

// Sculpture centre in texture coordinates (origin bottom-left), used to place the zenith aura.
function sculptureScreenCentre(model: Float32Array, viewProjection: Float32Array, width: number, height: number) {
  const point = projectWorldPoint([model[12], model[13], model[14]], viewProjection, width, height)
  return { x: point.x / width, y: 1 - point.y / height }
}

const SKY_VS = `#version 300 es
out vec2 vUv;
void main() {
  vec2 corner = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  vUv = corner;
  gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}`

const SKY_FS = `#version 300 es
precision highp float;
in vec2 vUv;
uniform vec2 uHalo;
uniform float uAspect;
uniform vec3 uAbyss;
uniform vec3 uAura;
out vec4 outColor;
void main() {
  vec3 col = mix(uAbyss, uAbyss * 1.38 + vec3(0.004, 0.004, 0.008), smoothstep(0.05, 1.0, vUv.y));
  vec2 d = (vUv - uHalo) * vec2(uAspect, 1.0);
  float r2 = dot(d, d);
  col += uAura * exp(-r2 * 4.2) * 0.17;
  col += vec3(0.98, 0.86, 0.6) * exp(-r2 * 24.0) * 0.045;
  vec2 v = (vUv - 0.5) * vec2(uAspect * 0.78, 1.0);
  col *= mix(0.66, 1.0, smoothstep(1.05, 0.25, length(v)));
  float dither = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
  outColor = vec4(col + dither / 255.0, 1.0);
}`

const STAR_VS = `#version 300 es
layout(location=0) in vec3 aPos;
layout(location=1) in float aSize;
layout(location=2) in float aGold;
layout(location=3) in float aPhase;
uniform mat4 uViewProj;
uniform mat4 uModel;
uniform float uPixelRatio;
uniform float uTime;
out float vGold;
out float vGlow;
void main() {
  vGold = aGold;
  vGlow = 0.72 + 0.28 * sin(uTime * 0.6 + aPhase);
  gl_PointSize = max(1.0, aSize * uPixelRatio * 2.0);
  gl_Position = uViewProj * uModel * vec4(aPos, 1.0);
}`

const STAR_FS = `#version 300 es
precision highp float;
in float vGold;
in float vGlow;
uniform vec3 uGold;
uniform vec3 uPearl;
out vec4 outColor;
void main() {
  float d = length(gl_PointCoord - 0.5) * 2.0;
  float a = pow(1.0 - smoothstep(0.0, 1.0, d), 2.0) * vGlow * 0.72;
  if (a < 0.004) discard;
  outColor = vec4(mix(uPearl, uGold, vGold), a);
}`

const FLOOR_VS = `#version 300 es
layout(location=0) in vec2 aCorner;
uniform mat4 uViewProj;
uniform float uFloorY;
uniform float uRadius;
out vec3 vWorld;
void main() {
  vWorld = vec3(aCorner.x * uRadius, uFloorY, aCorner.y * uRadius);
  gl_Position = uViewProj * vec4(vWorld, 1.0);
}`

const FLOOR_FS = `#version 300 es
precision highp float;
in vec3 vWorld;
uniform vec3 uEye;
uniform vec3 uKey;
uniform vec3 uRings;
uniform vec3 uGold;
uniform vec3 uSlate;
uniform float uRadius;
uniform float uTime;
uniform float uTicks;
uniform float uCardinal;
out vec4 outColor;
const float TAU = 6.28318530718;
// Anti-aliased line of half-width w around d = 0, one pixel of smoothing via fwidth.
float line(float d, float w) {
  float aa = max(fwidth(d), 1e-4);
  return 1.0 - smoothstep(w, w + aa * 1.25, abs(d));
}
float within(float r, float a, float b) {
  float aa = max(fwidth(r), 1e-4);
  return smoothstep(a - aa, a + aa, r) * (1.0 - smoothstep(b - aa, b + aa, r));
}
void main() {
  vec2 p = vWorld.xz;
  float r = length(p);
  float ang = atan(p.y, p.x);
  vec3 V = normalize(uEye - vWorld);
  float fres = pow(1.0 - max(V.y, 0.0), 3.0);

  float grain = sin(p.x * 23.0 + p.y * 7.0) * sin(p.x * 5.0 - p.y * 19.0);
  vec3 col = vec3(0.028, 0.031, 0.040) * (1.0 + 0.07 * grain);
  col += vec3(0.06, 0.068, 0.088) * fres;
  col += uGold * exp(-r * r * 1.7) * 0.2;

  float gold = line(r - uRings.x, 0.008) * 0.85 + line(r - uRings.z, 0.011) * 0.9;
  gold += line(r - (uRings.z - 0.07), 0.003) * 0.32 + line(r - (uRings.x - 0.05), 0.0025) * 0.26;
  float slate = line(r - uRings.y, 0.006) * 0.62;

  float cell = ang / TAU * uTicks;
  float index = floor(cell + 0.5);
  float cardinal = 1.0 - step(0.5, mod(index + 0.25, uCardinal));
  float arc = abs(cell - index) * TAU * r / uTicks;
  float tickBand = within(r, uRings.z + 0.04, uRings.z + mix(0.15, 0.28, cardinal));
  float tick = line(arc, mix(0.0035, 0.008, cardinal)) * tickBand;
  gold += tick * cardinal * 0.95;
  slate += tick * (1.0 - cardinal) * 0.75;

  float spokeCell = ang / TAU * (uTicks / uCardinal);
  float spokeArc = abs(spokeCell - floor(spokeCell + 0.5)) * TAU * r / (uTicks / uCardinal);
  slate += line(spokeArc, 0.002) * within(r, uRings.x + 0.08, uRings.z - 0.1) * 0.3;

  float phase = fract(uTime * 0.07);
  float waveRadius = phase * (uRings.z + 0.3);
  gold += exp(-pow((r - waveRadius) / 0.05, 2.0)) * sin(phase * 3.14159) * 0.32;

  col += uGold * gold + uSlate * slate;
  float glint = pow(max(dot(vec3(0.0, 1.0, 0.0), normalize(uKey + V)), 0.0), 140.0);
  col += vec3(1.0, 0.87, 0.64) * glint * 0.1;

  float alpha = 1.0 - smoothstep(uRadius * 0.8, uRadius, r);
  if (alpha < 0.003) discard;
  outColor = vec4(col, alpha * 0.94);
}`

const SOLID_VS = `#version 300 es
layout(location=0) in vec3 aPos;
layout(location=1) in vec3 aNormal;
layout(location=2) in float aMat;
uniform mat4 uViewProj;
uniform mat4 uModel;
uniform vec3 uAlbedo[5];
uniform vec3 uRim[5];
uniform vec2 uSurface[5];
out vec3 vWorld;
out vec3 vNormal;
flat out vec3 vAlbedo;
flat out vec3 vRim;
flat out vec2 vSurface;
void main() {
  int slot = clamp(int(aMat + 0.5), 0, 4);
  vAlbedo = uAlbedo[slot];
  vRim = uRim[slot];
  vSurface = uSurface[slot];
  vec4 world = uModel * vec4(aPos, 1.0);
  vWorld = world.xyz;
  vNormal = mat3(uModel) * aNormal;
  gl_Position = uViewProj * world;
}`

const SOLID_FS = `#version 300 es
precision highp float;
in vec3 vWorld;
in vec3 vNormal;
flat in vec3 vAlbedo;
flat in vec3 vRim;
flat in vec2 vSurface;
uniform vec3 uEye;
uniform vec3 uKey;
uniform vec3 uFill;
uniform float uFacing;
uniform float uMirror;
uniform float uFloorY;
out vec4 outColor;
void main() {
  vec3 N = normalize(vNormal);
  bool front = (gl_FrontFacing ? uFacing : -uFacing) > 0.0;
  if (!front) N = -N;
  vec3 V = normalize(uEye - vWorld);
  float metal = vSurface.x;
  float gloss = vSurface.y;
  float fresnel = pow(1.0 - abs(dot(N, V)), 2.6);
  float key = max(dot(N, uKey), 0.0);
  float fill = max(dot(N, uFill), 0.0);
  float spec = pow(max(dot(N, normalize(uKey + V)), 0.0), gloss);
  float coolSpec = pow(max(dot(N, normalize(uFill + V)), 0.0), gloss * 0.5);
  vec3 keyColor = vec3(1.0, 0.87, 0.64);
  vec3 fillColor = vec3(0.50, 0.62, 0.86);

  vec3 col = vAlbedo * (0.16 + 0.8 * key * keyColor + 0.3 * fill * fillColor) * (1.0 - 0.5 * metal);
  col += mix(vec3(1.0, 0.95, 0.84), vAlbedo, metal) * spec * mix(0.6, 1.4, metal);
  col += fillColor * coolSpec * 0.16;
  col += vRim * fresnel * mix(0.95, 0.42, metal);
  col += vAlbedo * metal * (0.2 * max(N.y, 0.0) + 0.14 * max(-N.y, 0.0));
  col += vec3(0.83, 0.64, 0.30) * max(-N.y, 0.0) * 0.1 * exp(-(vWorld.y - uFloorY) * 1.2);
  if (!front) col *= 0.66;
  col *= mix(0.78, 1.0, smoothstep(uFloorY, uFloorY + 2.4, vWorld.y));
  col = col / (1.0 + 0.22 * col);

  float alpha = 1.0;
  if (uMirror > 0.5) {
    alpha = 0.3 * exp(-max(uFloorY - vWorld.y, 0.0) * 1.25) * (1.0 - smoothstep(1.6, 2.7, length(vWorld.xz)));
    col *= vec3(0.86, 0.88, 0.95);
  }
  outColor = vec4(col, alpha);
}`

const EDGE_VS = `#version 300 es
layout(location=0) in vec3 aPos;
layout(location=1) in float aMat;
uniform mat4 uViewProj;
uniform mat4 uModel;
uniform vec4 uEdge[5];
uniform vec3 uEye;
uniform float uMirror;
uniform float uFloorY;
out vec4 vColor;
void main() {
  int slot = clamp(int(aMat + 0.5), 0, 4);
  vec4 world = uModel * vec4(aPos, 1.0);
  vec4 c = uEdge[slot];
  c.a *= mix(1.0, 0.45, smoothstep(4.8, 7.6, length(uEye - world.xyz)));
  if (uMirror > 0.5) c.a *= 0.28 * exp(-max(uFloorY - world.y, 0.0) * 1.25) * (1.0 - smoothstep(1.6, 2.7, length(world.xz)));
  vColor = c;
  gl_Position = uViewProj * world;
}`

const EDGE_FS = `#version 300 es
precision highp float;
in vec4 vColor;
out vec4 outColor;
void main() { outColor = vColor; }`

type Program = { program: WebGLProgram; uniform: (name: string) => WebGLUniformLocation | null }
type Resources = {
  sky: Program; stars: Program; floor: Program; solid: Program; edges: Program
  skyArray: WebGLVertexArrayObject
  starArray: WebGLVertexArrayObject; starBuffer: WebGLBuffer; starTotal: number
  floorArray: WebGLVertexArrayObject; floorBuffer: WebGLBuffer
  solidArray: WebGLVertexArrayObject; solidBuffer: WebGLBuffer
  edgeArray: WebGLVertexArrayObject; edgeBuffer: WebGLBuffer
}

function compile(gl: WebGL2RenderingContext, vertex: string, fragment: string): Program | null {
  const program = gl.createProgram()
  const shaders = [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const
  const created: WebGLShader[] = []
  for (const [type, source] of shaders) {
    const shader = gl.createShader(type)
    if (!shader) break
    gl.shaderSource(shader, source)
    gl.compileShader(shader)
    gl.attachShader(program, shader)
    created.push(shader)
  }
  if (created.length === 2) gl.linkProgram(program)
  for (const shader of created) {
    gl.detachShader(program, shader)
    gl.deleteShader(shader)
  }
  if (created.length !== 2 || !gl.getProgramParameter(program, gl.LINK_STATUS)) {
    gl.deleteProgram(program)
    return null
  }
  const locations = new Map<string, WebGLUniformLocation | null>()
  return {
    program,
    uniform: name => {
      if (!locations.has(name)) locations.set(name, gl.getUniformLocation(program, name))
      return locations.get(name)!
    },
  }
}

// Interleaved float attributes: [location, components] in buffer order.
function vertexArray(gl: WebGL2RenderingContext, buffer: WebGLBuffer, layout: [number, number][]) {
  const array = gl.createVertexArray()
  gl.bindVertexArray(array)
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
  const stride = layout.reduce((sum, [, size]) => sum + size, 0) * 4
  let offset = 0
  for (const [location, size] of layout) {
    gl.enableVertexAttribArray(location)
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, stride, offset)
    offset += size * 4
  }
  gl.bindVertexArray(null)
  return array
}

function starData(stars: StarPoint[]) {
  const data = new Float32Array(stars.length * 6)
  stars.forEach((star, index) => data.set([star.x, star.y, star.z, star.size, star.gold, star.phase], index * 6))
  return data
}

function createResources(gl: WebGL2RenderingContext): Resources | null {
  const sky = compile(gl, SKY_VS, SKY_FS)
  const stars = compile(gl, STAR_VS, STAR_FS)
  const floor = compile(gl, FLOOR_VS, FLOOR_FS)
  const solid = compile(gl, SOLID_VS, SOLID_FS)
  const edges = compile(gl, EDGE_VS, EDGE_FS)
  if (!sky || !stars || !floor || !solid || !edges) {
    for (const program of [sky, stars, floor, solid, edges]) if (program) gl.deleteProgram(program.program)
    return null
  }

  const starBuffer = gl.createBuffer()
  const field = starData(buildConstellationField(starCount))
  gl.bindBuffer(gl.ARRAY_BUFFER, starBuffer)
  gl.bufferData(gl.ARRAY_BUFFER, field, gl.STATIC_DRAW)
  const floorBuffer = gl.createBuffer()
  gl.bindBuffer(gl.ARRAY_BUFFER, floorBuffer)
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW)
  const solidBuffer = gl.createBuffer()
  const edgeBuffer = gl.createBuffer()

  const resources: Resources = {
    sky, stars, floor, solid, edges,
    skyArray: gl.createVertexArray(),
    starArray: vertexArray(gl, starBuffer, [[0, 3], [1, 1], [2, 1], [3, 1]]), starBuffer, starTotal: field.length / 6,
    floorArray: vertexArray(gl, floorBuffer, [[0, 2]]), floorBuffer,
    solidArray: vertexArray(gl, solidBuffer, [[0, 3], [1, 3], [2, 1]]), solidBuffer,
    edgeArray: vertexArray(gl, edgeBuffer, [[0, 3], [1, 1]]), edgeBuffer,
  }

  // Material tables never change, so set them once per program.
  gl.useProgram(solid.program)
  gl.uniform3fv(solid.uniform('uAlbedo'), materialSlots.flatMap(slot => materials[slot].albedo))
  gl.uniform3fv(solid.uniform('uRim'), materialSlots.flatMap(slot => materials[slot].rim))
  gl.uniform2fv(solid.uniform('uSurface'), materialSlots.flatMap(slot => [materials[slot].metal, materials[slot].gloss]))
  gl.uniform3fv(solid.uniform('uKey'), keyLight)
  gl.uniform3fv(solid.uniform('uFill'), fillLight)
  gl.uniform1f(solid.uniform('uFloorY'), floorY)
  gl.useProgram(edges.program)
  gl.uniform4fv(edges.uniform('uEdge'), materialSlots.flatMap(slot => materials[slot].edge))
  gl.uniform1f(edges.uniform('uFloorY'), floorY)
  gl.useProgram(floor.program)
  gl.uniform1f(floor.uniform('uFloorY'), floorY)
  gl.uniform1f(floor.uniform('uRadius'), floorRadius)
  gl.uniform3fv(floor.uniform('uRings'), orbitRings)
  gl.uniform3fv(floor.uniform('uGold'), engravedGold)
  gl.uniform3fv(floor.uniform('uSlate'), coolSlate)
  gl.uniform3fv(floor.uniform('uKey'), keyLight)
  gl.uniform1f(floor.uniform('uTicks'), tickCount)
  gl.uniform1f(floor.uniform('uCardinal'), cardinalEvery)
  gl.useProgram(stars.program)
  gl.uniform3fv(stars.uniform('uGold'), engravedGold)
  gl.uniform3fv(stars.uniform('uPearl'), pearl)
  gl.useProgram(sky.program)
  gl.uniform3fv(sky.uniform('uAbyss'), abyss)
  gl.uniform3fv(sky.uniform('uAura'), auraGold)
  gl.useProgram(null)
  return resources
}

function releaseResources(gl: WebGL2RenderingContext, resources: Resources) {
  for (const array of [resources.skyArray, resources.starArray, resources.floorArray, resources.solidArray, resources.edgeArray]) {
    gl.deleteVertexArray(array)
  }
  for (const buffer of [resources.starBuffer, resources.floorBuffer, resources.solidBuffer, resources.edgeBuffer]) gl.deleteBuffer(buffer)
  for (const { program } of [resources.sky, resources.stars, resources.floor, resources.solid, resources.edges]) gl.deleteProgram(program)
}

export function createGlObservatory(canvas: HTMLCanvasElement, specimen: MathSpecimenId, onUnavailable: () => void): ObservatoryRenderer | null {
  const context = canvas.getContext('webgl2', { antialias: true, alpha: false, powerPreference: 'low-power' })
  if (!context || context.isContextLost()) return null
  const gl: WebGL2RenderingContext = context
  let resources = createResources(gl)
  if (!resources) return null

  let current = specimen
  let mesh: MathTriangleMesh = buildMathSpecimen(current, 'high')
  let facing = meshFacing(mesh)
  let lost = false
  let disposed = false
  let lastFrame: ObservatoryFrame | null = null

  function uploadMesh() {
    if (!resources) return
    gl.bindBuffer(gl.ARRAY_BUFFER, resources.solidBuffer)
    gl.bufferData(gl.ARRAY_BUFFER, mesh.vertices, gl.STATIC_DRAW)
    gl.bindBuffer(gl.ARRAY_BUFFER, resources.edgeBuffer)
    gl.bufferData(gl.ARRAY_BUFFER, mesh.edges, gl.STATIC_DRAW)
    gl.bindBuffer(gl.ARRAY_BUFFER, null)
  }
  uploadMesh()

  function resize() {
    const ratio = clampedPixelRatio()
    const width = Math.max(1, Math.round(canvas.clientWidth * ratio))
    const height = Math.max(1, Math.round(canvas.clientHeight * ratio))
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
  }

  function drawSculpture(r: Resources, viewProjection: Float32Array, eye: Vec3, model: Float32Array, mirror: boolean) {
    gl.useProgram(r.solid.program)
    gl.uniformMatrix4fv(r.solid.uniform('uViewProj'), false, viewProjection)
    gl.uniformMatrix4fv(r.solid.uniform('uModel'), false, model)
    gl.uniform3fv(r.solid.uniform('uEye'), eye)
    gl.uniform1f(r.solid.uniform('uFacing'), mirror ? -facing : facing)
    gl.uniform1f(r.solid.uniform('uMirror'), mirror ? 1 : 0)
    gl.bindVertexArray(r.solidArray)
    gl.enable(gl.POLYGON_OFFSET_FILL)
    gl.polygonOffset(1, 1)
    gl.drawArrays(gl.TRIANGLES, 0, mesh.vertexCount)
    gl.disable(gl.POLYGON_OFFSET_FILL)

    gl.useProgram(r.edges.program)
    gl.uniformMatrix4fv(r.edges.uniform('uViewProj'), false, viewProjection)
    gl.uniformMatrix4fv(r.edges.uniform('uModel'), false, model)
    gl.uniform3fv(r.edges.uniform('uEye'), eye)
    gl.uniform1f(r.edges.uniform('uMirror'), mirror ? 1 : 0)
    gl.bindVertexArray(r.edgeArray)
    gl.depthMask(false)
    gl.drawArrays(gl.LINES, 0, mesh.edgeVertexCount)
    gl.depthMask(true)
  }

  function draw(frame: ObservatoryFrame) {
    const r = resources
    if (!r || lost || disposed) return
    resize()
    const { width, height } = canvas
    const { eye, viewProjection } = observatoryCamera(frame, width / height)
    const model = sculptureModel(current, frame.time)
    const halo = sculptureScreenCentre(model, viewProjection, width, height)
    gl.viewport(0, 0, width, height)
    gl.clearColor(abyss[0], abyss[1], abyss[2], 1)
    gl.clearDepth(1)
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT)
    gl.enable(gl.BLEND)
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
    gl.disable(gl.CULL_FACE)

    gl.disable(gl.DEPTH_TEST)
    gl.useProgram(r.sky.program)
    gl.uniform2f(r.sky.uniform('uHalo'), halo.x, halo.y)
    gl.uniform1f(r.sky.uniform('uAspect'), width / height)
    gl.bindVertexArray(r.skyArray)
    gl.drawArrays(gl.TRIANGLES, 0, 3)

    gl.useProgram(r.stars.program)
    gl.uniformMatrix4fv(r.stars.uniform('uViewProj'), false, viewProjection)
    gl.uniformMatrix4fv(r.stars.uniform('uModel'), false, constellationModel(frame.time))
    gl.uniform1f(r.stars.uniform('uPixelRatio'), clampedPixelRatio())
    gl.uniform1f(r.stars.uniform('uTime'), frame.time)
    gl.bindVertexArray(r.starArray)
    gl.drawArrays(gl.POINTS, 0, r.starTotal)

    // The floor only blends over the sky; the mirrored sculpture then shows through it.
    gl.useProgram(r.floor.program)
    gl.uniformMatrix4fv(r.floor.uniform('uViewProj'), false, viewProjection)
    gl.uniform3fv(r.floor.uniform('uEye'), eye)
    gl.uniform1f(r.floor.uniform('uTime'), frame.time)
    gl.bindVertexArray(r.floorArray)
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)

    gl.enable(gl.DEPTH_TEST)
    gl.depthFunc(gl.LEQUAL)
    drawSculpture(r, viewProjection, eye, mat4Multiply(floorMirror, model), true)
    gl.clear(gl.DEPTH_BUFFER_BIT)
    drawSculpture(r, viewProjection, eye, model, false)
    gl.bindVertexArray(null)
  }

  function contextLost(event: Event) {
    event.preventDefault()
    lost = true
    resources = null
  }

  function contextRestored() {
    resources = createResources(gl)
    if (!resources) {
      onUnavailable()
      return
    }
    lost = false
    uploadMesh()
    if (lastFrame) draw(lastFrame)
  }

  // Resizing clears the drawing buffer, so repaint the last frame even while paused.
  const observer = new ResizeObserver(() => {
    if (lastFrame) draw(lastFrame)
  })
  canvas.addEventListener('webglcontextlost', contextLost)
  canvas.addEventListener('webglcontextrestored', contextRestored)
  observer.observe(canvas)

  return {
    engine: 'webgl2',
    setSpecimen(id) {
      current = id
      mesh = buildMathSpecimen(id, 'high')
      facing = meshFacing(mesh)
      uploadMesh()
      if (lastFrame) draw(lastFrame)
    },
    renderFrame(frame) {
      lastFrame = frame
      draw(frame)
    },
    dispose() {
      if (disposed) return
      disposed = true
      observer.disconnect()
      canvas.removeEventListener('webglcontextlost', contextLost)
      canvas.removeEventListener('webglcontextrestored', contextRestored)
      if (resources && !gl.isContextLost()) releaseResources(gl, resources)
      resources = null
      // Free the context now instead of waiting for garbage collection; the canvas is not reused.
      gl.getExtension('WEBGL_lose_context')?.loseContext()
    },
  }
}
