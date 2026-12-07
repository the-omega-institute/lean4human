// WebGL2 renderer for the ambient mathematical orrery behind the home and story
// heroes: an obsidian sky that returns to the page background at every edge, a
// reflective 72-tick astrolabe deck, a drifting constellation, the lead
// structure in high detail at the centre and the other three trureturing-books
// structures in low detail orbiting the outer ring. Returns null when WebGL2 or
// a shader is unavailable so the caller can switch to Canvas2D.
import {
  buildConstellationField,
  buildMathSpecimen,
  getMathSpecimenInfo,
  mat4LookAt,
  mat4Multiply,
  mat4Perspective,
  mat4RotateY,
  mathSpecimenIds,
  orbitCameraPosition,
  projectWorldPoint,
} from './mathModels'
import type { MathMaterialSlot, MathSpecimenId, MathTriangleMesh, StarPoint } from './mathModels'

export type Vec3 = [number, number, number]

// One moment of the scene. Time drives every motion; yaw and pitch (radians)
// offset the resting camera for the pointer parallax.
export type ObservatoryFrame = { time: number; yaw: number; pitch: number }

export type ObservatoryRenderer = {
  readonly engine: 'webgl2' | 'canvas2d'
  renderFrame(frame: ObservatoryFrame): void
  dispose(): void
}

// Scene constants shared with observatoryCanvas.ts so both paths draw the same orrery.
export const floorY = -1.55
export const floorRadius = 3.9
// Inner gold, slate and outer gold rings. The outer gold ring is the companions' track.
export const orbitRings: Vec3 = [1.2, 1.95, 2.65]
export const outerRing = 3.4
export const tickCount = 72
export const cardinalEvery = 6
export const starCount = 240
export const keyLight: Vec3 = normalize([-0.48, 0.82, 0.42])
export const fillLight: Vec3 = normalize([0.62, 0.22, -0.75])
export const engravedGold: Vec3 = [0.906, 0.761, 0.471]
export const auraGold: Vec3 = [0.831, 0.635, 0.298]
export const coolSlate: Vec3 = [0.48, 0.54, 0.64]
export const pearl: Vec3 = [0.9, 0.92, 0.96]
// Exactly --bg (#0b0c0f), so the canvas border matches the page.
export const abyss: Vec3 = [11 / 255, 12 / 255, 15 / 255]

export type SurfaceMaterial = { albedo: Vec3; rim: Vec3; metal: number; gloss: number; edge: [number, number, number, number] }
export const materials: Record<MathMaterialSlot, SurfaceMaterial> = {
  0: { albedo: [0.11, 0.13, 0.17], rim: [0.91, 0.72, 0.40], metal: 0, gloss: 96, edge: [0.72, 0.76, 0.83, 0.34] },
  1: { albedo: [0.91, 0.76, 0.47], rim: [1.0, 0.90, 0.66], metal: 1, gloss: 42, edge: [0.906, 0.761, 0.471, 0.9] },
  2: { albedo: [0.24, 0.29, 0.38], rim: [0.93, 0.86, 0.70], metal: 0.2, gloss: 72, edge: [0.76, 0.80, 0.87, 0.42] },
  3: { albedo: [0.42, 0.83, 0.63], rim: [0.66, 0.95, 0.80], metal: 0.15, gloss: 56, edge: [0.42, 0.83, 0.63, 0.82] },
  4: { albedo: [0.50, 0.73, 0.98], rim: [0.72, 0.85, 1.0], metal: 0.15, gloss: 56, edge: [0.50, 0.73, 0.98, 0.82] },
}
const materialSlots = [0, 1, 2, 3, 4] as const

// mathModels scales every structure to this bounding radius.
const sculptureRadius = 1.45
// Companions: three structures a third of a turn apart on the outer gold ring.
const companionOrbit = orbitRings[2]
const companionScale = 0.43
const companionHeight = floorY + companionScale * sculptureRadius + 0.22
// At time 0 one companion stands back right, one front and one back left,
// so a reduced-motion still shows all four structures.
const companionPhase = -0.4
const revolution = 0.045 // radians per second: one revolution in about 140 s
const leadSpin = 0.8 // times the specimen's own orbit speed
const companionSpin = 1.3

const tau = Math.PI * 2
const cameraTargetY = -0.6
const cameraDistance = 10
const cameraPitch = 0.28
const fieldOfView = 34 * Math.PI / 180
// mathModels: a positive frustum shift moves the optical centre left. On wide
// canvases the negative shift composes the orrery right of the headline; on
// stacked layouts the vertical shift lowers it behind the actions instead.
const sideShift = -0.33
const belowShift = 0.58

function normalize([x, y, z]: Vec3): Vec3 {
  const length = Math.hypot(x, y, z) || 1
  return [x / length, y / length, z / length]
}

// Device pixels per CSS pixel, capped at 2 and at a total pixel budget so a
// full-bleed canvas on a large screen does not shade millions of pixels a frame.
export function canvasPixelRatio(width: number, height: number, budget: number) {
  const area = Math.max(width * height, 1)
  return Math.max(1, Math.min(window.devicePixelRatio || 1, 2, Math.sqrt(budget / area)))
}

// 0 for portrait canvases, 1 from aspect 1.25, smooth in between.
function wideness(aspect: number) {
  const t = Math.min(1, Math.max(0, (aspect - 1.05) / 0.2))
  return t * t * (3 - 2 * t)
}

export function observatoryCamera(frame: ObservatoryFrame, aspect: number) {
  const wide = wideness(aspect)
  // Narrower canvases step back so the orrery keeps its margins.
  const distance = cameraDistance * Math.max(1, (2.4 / aspect) ** 0.3, (1.15 / aspect) ** 0.6)
  const eye = orbitCameraPosition(frame.yaw, cameraPitch + frame.pitch, distance, cameraTargetY)
  const view = mat4LookAt(eye, [0, cameraTargetY, 0], [0, 1, 0])
  const projection = mat4Perspective(fieldOfView, aspect, 0.1, 80, sideShift * wide)
  // Column 2, row 1: the vertical counterpart of ndcShiftX. Positive moves the scene down.
  projection[9] = belowShift * (1 - wide)
  return { eye, distance, viewProjection: mat4Multiply(projection, view) }
}

// Column-major translate · rotateY · uniform scale.
function placement(x: number, y: number, z: number, turn: number, scale: number) {
  const c = Math.cos(turn) * scale, s = Math.sin(turn) * scale
  return new Float32Array([c, 0, -s, 0, 0, scale, 0, 0, s, 0, c, 0, x, y, z, 1])
}

export function companionsOf(lead: MathSpecimenId): MathSpecimenId[] {
  return mathSpecimenIds.filter(id => id !== lead)
}

type Sculpture = { specimen: MathSpecimenId; lead: boolean; model: Float32Array }

// The lead levitates over the centre and turns on its own axis; each companion
// revolves on the outer ring, floats on its own phase and turns at its own speed.
export function orrerySculptures(lead: MathSpecimenId, time: number): Sculpture[] {
  const info = getMathSpecimenInfo(lead)
  const sculptures: Sculpture[] = [{
    specimen: lead,
    lead: true,
    model: placement(0, info.verticalOffset + 0.06 * Math.sin(time * 0.9), 0, -(info.defaultYaw + info.orbitSpeed * leadSpin * time), 1),
  }]
  companionsOf(lead).forEach((specimen, index) => {
    const companion = getMathSpecimenInfo(specimen)
    const angle = companionPhase + index * tau / 3 + revolution * time
    sculptures.push({
      specimen,
      lead: false,
      model: placement(
        companionOrbit * Math.cos(angle),
        companionHeight + 0.07 * Math.sin(time * 0.75 + index * 2.1),
        companionOrbit * Math.sin(angle),
        -(companion.defaultYaw + companion.orbitSpeed * companionSpin * time),
        companionScale,
      ),
    })
  })
  return sculptures
}

export function constellationModel(time: number) {
  return mat4RotateY(-time * 0.018)
}

// Distance from the eye to a model's origin, for back-to-front ordering.
function modelDistance(model: Float32Array, eye: Vec3) {
  return Math.hypot(model[12] - eye[0], model[13] - eye[1], model[14] - eye[2])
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

const glsl = (value: number) => value.toFixed(4)
// Reflections fade out before the deck does.
const MIRROR_FADE = `(1.0 - smoothstep(${glsl(floorRadius * 0.76)}, ${glsl(floorRadius * 0.96)}, length(world.xz)))`

const SKY_VS = `#version 300 es
out vec2 vUv;
void main() {
  vec2 corner = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  vUv = corner;
  gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}`

// Every term is weighted by a border fade, so the outermost pixels are exactly --bg.
const SKY_FS = `#version 300 es
precision highp float;
in vec2 vUv;
uniform vec2 uHalo;
uniform float uAspect;
uniform vec3 uAbyss;
uniform vec3 uAura;
out vec4 outColor;
void main() {
  float border = smoothstep(0.0, 0.2, vUv.x) * smoothstep(1.0, 0.84, vUv.x)
    * smoothstep(0.0, 0.24, vUv.y) * smoothstep(1.0, 0.78, vUv.y);
  vec2 d = (vUv - uHalo) * vec2(uAspect, 1.0);
  float r2 = dot(d, d);
  vec3 glow = uAura * exp(-r2 * 7.0) * 0.15 + vec3(0.98, 0.86, 0.6) * exp(-r2 * 30.0) * 0.05;
  glow += vec3(0.010, 0.011, 0.016) * smoothstep(0.2, 1.0, vUv.y);
  float dither = (fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - 0.5) / 255.0;
  outColor = vec4(uAbyss + (glow + dither) * border, 1.0);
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
  vec4 clip = uViewProj * uModel * vec4(aPos, 1.0);
  vec2 ndc = clip.xy / max(clip.w, 1e-4);
  vGold = aGold;
  vGlow = (0.72 + 0.28 * sin(uTime * 0.6 + aPhase)) * smoothstep(1.0, 0.72, abs(ndc.x)) * smoothstep(1.0, 0.62, abs(ndc.y));
  gl_PointSize = max(1.0, aSize * uPixelRatio * 2.0);
  gl_Position = clip;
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
uniform float uOuter;
uniform vec3 uGold;
uniform vec3 uSlate;
uniform vec3 uAbyss;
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
  vec3 col = uAbyss * (0.8 + 0.06 * grain);
  col += vec3(0.05, 0.056, 0.072) * fres;
  col += uGold * exp(-r * r * 0.9) * 0.16;

  float gold = line(r - uRings.x, 0.01) * 0.8 + line(r - uRings.z, 0.014) * 0.95;
  gold += line(r - (uRings.z - 0.08), 0.004) * 0.32 + line(r - (uRings.x - 0.06), 0.003) * 0.26;
  float slate = line(r - uRings.y, 0.008) * 0.6 + line(r - uOuter, 0.007) * 0.42;

  float cell = ang / TAU * uTicks;
  float index = floor(cell + 0.5);
  float cardinal = 1.0 - step(0.5, mod(index + 0.25, uCardinal));
  float arc = abs(cell - index) * TAU * r / uTicks;
  float tickBand = within(r, uRings.z + 0.05, uRings.z + mix(0.2, 0.38, cardinal));
  float tick = line(arc, mix(0.0045, 0.01, cardinal)) * tickBand;
  gold += tick * cardinal * 0.95;
  slate += tick * (1.0 - cardinal) * 0.75;

  float spokeCell = ang / TAU * (uTicks / uCardinal);
  float spokeArc = abs(spokeCell - floor(spokeCell + 0.5)) * TAU * r / (uTicks / uCardinal);
  slate += line(spokeArc, 0.0025) * within(r, uRings.x + 0.08, uRings.z - 0.12) * 0.3;

  float phase = fract(uTime * 0.06);
  float waveRadius = phase * (uOuter + 0.2);
  gold += exp(-pow((r - waveRadius) / 0.06, 2.0)) * sin(phase * 3.14159) * 0.28;

  col += uGold * gold + uSlate * slate;
  float glint = pow(max(dot(vec3(0.0, 1.0, 0.0), normalize(uKey + V)), 0.0), 140.0);
  col += vec3(1.0, 0.87, 0.64) * glint * 0.1;

  float alpha = 1.0 - smoothstep(uRadius * 0.7, uRadius, r);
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
  // Models only rotate and scale uniformly, so the upper 3x3 carries normals.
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
    vec3 world = vWorld;
    alpha = 0.3 * exp(-max(uFloorY - world.y, 0.0) * 1.25) * ${MIRROR_FADE};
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
uniform vec2 uEdgeFade;
uniform float uEdgeAlpha;
uniform float uMirror;
uniform float uFloorY;
out vec4 vColor;
void main() {
  int slot = clamp(int(aMat + 0.5), 0, 4);
  vec4 world = uModel * vec4(aPos, 1.0);
  vec4 c = uEdge[slot];
  c.a *= uEdgeAlpha * mix(1.0, 0.45, smoothstep(uEdgeFade.x, uEdgeFade.y, length(uEye - world.xyz)));
  if (uMirror > 0.5) c.a *= 0.28 * exp(-max(uFloorY - world.y, 0.0) * 1.25) * ${MIRROR_FADE};
  vColor = c;
  gl_Position = uViewProj * world;
}`

const EDGE_FS = `#version 300 es
precision highp float;
in vec4 vColor;
out vec4 outColor;
void main() { outColor = vColor; }`

type Program = { program: WebGLProgram; uniform: (name: string) => WebGLUniformLocation | null }
type GpuMesh = {
  solidArray: WebGLVertexArrayObject; solidBuffer: WebGLBuffer; vertexCount: number
  edgeArray: WebGLVertexArrayObject; edgeBuffer: WebGLBuffer; edgeVertexCount: number
  facing: number
}
type Resources = {
  sky: Program; stars: Program; floor: Program; solid: Program; edges: Program
  skyArray: WebGLVertexArrayObject
  starArray: WebGLVertexArrayObject; starBuffer: WebGLBuffer; starTotal: number
  floorArray: WebGLVertexArrayObject; floorBuffer: WebGLBuffer
  meshes: Map<MathSpecimenId, GpuMesh>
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

function staticBuffer(gl: WebGL2RenderingContext, data: Float32Array) {
  const buffer = gl.createBuffer()
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
  gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW)
  return buffer
}

function uploadMesh(gl: WebGL2RenderingContext, mesh: MathTriangleMesh): GpuMesh {
  const solidBuffer = staticBuffer(gl, mesh.vertices)
  const edgeBuffer = staticBuffer(gl, mesh.edges)
  return {
    solidArray: vertexArray(gl, solidBuffer, [[0, 3], [1, 3], [2, 1]]), solidBuffer, vertexCount: mesh.vertexCount,
    edgeArray: vertexArray(gl, edgeBuffer, [[0, 3], [1, 1]]), edgeBuffer, edgeVertexCount: mesh.edgeVertexCount,
    facing: meshFacing(mesh),
  }
}

function starData(stars: StarPoint[]) {
  const data = new Float32Array(stars.length * 6)
  stars.forEach((star, index) => data.set([star.x, star.y, star.z, star.size, star.gold, star.phase], index * 6))
  return data
}

function createResources(gl: WebGL2RenderingContext, lead: MathSpecimenId): Resources | null {
  const sky = compile(gl, SKY_VS, SKY_FS)
  const stars = compile(gl, STAR_VS, STAR_FS)
  const floor = compile(gl, FLOOR_VS, FLOOR_FS)
  const solid = compile(gl, SOLID_VS, SOLID_FS)
  const edges = compile(gl, EDGE_VS, EDGE_FS)
  if (!sky || !stars || !floor || !solid || !edges) {
    for (const program of [sky, stars, floor, solid, edges]) if (program) gl.deleteProgram(program.program)
    return null
  }

  const field = starData(buildConstellationField(starCount))
  const starBuffer = staticBuffer(gl, field)
  const floorBuffer = staticBuffer(gl, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]))
  // The lead is the only structure seen up close; the companions use the low-detail mesh.
  const meshes = new Map<MathSpecimenId, GpuMesh>([[lead, uploadMesh(gl, buildMathSpecimen(lead, 'high'))]])
  for (const id of companionsOf(lead)) meshes.set(id, uploadMesh(gl, buildMathSpecimen(id, 'low')))
  gl.bindBuffer(gl.ARRAY_BUFFER, null)

  const resources: Resources = {
    sky, stars, floor, solid, edges,
    skyArray: gl.createVertexArray(),
    starArray: vertexArray(gl, starBuffer, [[0, 3], [1, 1], [2, 1], [3, 1]]), starBuffer, starTotal: field.length / 6,
    floorArray: vertexArray(gl, floorBuffer, [[0, 2]]), floorBuffer,
    meshes,
  }

  // Material tables and scene constants never change, so set them once per program.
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
  gl.uniform1f(floor.uniform('uOuter'), outerRing)
  gl.uniform3fv(floor.uniform('uGold'), engravedGold)
  gl.uniform3fv(floor.uniform('uSlate'), coolSlate)
  gl.uniform3fv(floor.uniform('uAbyss'), abyss)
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
  const arrays = [resources.skyArray, resources.starArray, resources.floorArray]
  const buffers = [resources.starBuffer, resources.floorBuffer]
  for (const mesh of resources.meshes.values()) {
    arrays.push(mesh.solidArray, mesh.edgeArray)
    buffers.push(mesh.solidBuffer, mesh.edgeBuffer)
  }
  for (const array of arrays) gl.deleteVertexArray(array)
  for (const buffer of buffers) gl.deleteBuffer(buffer)
  for (const { program } of [resources.sky, resources.stars, resources.floor, resources.solid, resources.edges]) gl.deleteProgram(program)
}

export function createGlObservatory(canvas: HTMLCanvasElement, lead: MathSpecimenId, onUnavailable: () => void): ObservatoryRenderer | null {
  const context = canvas.getContext('webgl2', { antialias: true, alpha: false, powerPreference: 'low-power' })
  if (!context || context.isContextLost()) return null
  const gl: WebGL2RenderingContext = context
  let resources = createResources(gl, lead)
  if (!resources) return null

  let lost = false
  let disposed = false
  let lastFrame: ObservatoryFrame | null = null

  function resize() {
    const ratio = canvasPixelRatio(canvas.clientWidth, canvas.clientHeight, 2.6e6)
    const width = Math.max(1, Math.round(canvas.clientWidth * ratio))
    const height = Math.max(1, Math.round(canvas.clientHeight * ratio))
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    return ratio
  }

  function drawSculpture(r: Resources, viewProjection: Float32Array, eye: Vec3, edgeFade: [number, number], sculpture: Sculpture, mirror: boolean) {
    const mesh = r.meshes.get(sculpture.specimen)
    if (!mesh) return
    const model = mirror ? mat4Multiply(floorMirror, sculpture.model) : sculpture.model
    gl.useProgram(r.solid.program)
    gl.uniformMatrix4fv(r.solid.uniform('uViewProj'), false, viewProjection)
    gl.uniformMatrix4fv(r.solid.uniform('uModel'), false, model)
    gl.uniform3fv(r.solid.uniform('uEye'), eye)
    gl.uniform1f(r.solid.uniform('uFacing'), mirror ? -mesh.facing : mesh.facing)
    gl.uniform1f(r.solid.uniform('uMirror'), mirror ? 1 : 0)
    gl.bindVertexArray(mesh.solidArray)
    gl.enable(gl.POLYGON_OFFSET_FILL)
    gl.polygonOffset(1, 1)
    gl.drawArrays(gl.TRIANGLES, 0, mesh.vertexCount)
    gl.disable(gl.POLYGON_OFFSET_FILL)

    gl.useProgram(r.edges.program)
    gl.uniformMatrix4fv(r.edges.uniform('uViewProj'), false, viewProjection)
    gl.uniformMatrix4fv(r.edges.uniform('uModel'), false, model)
    gl.uniform3fv(r.edges.uniform('uEye'), eye)
    gl.uniform2f(r.edges.uniform('uEdgeFade'), edgeFade[0], edgeFade[1])
    gl.uniform1f(r.edges.uniform('uEdgeAlpha'), sculpture.lead ? 1 : 0.8)
    gl.uniform1f(r.edges.uniform('uMirror'), mirror ? 1 : 0)
    gl.bindVertexArray(mesh.edgeArray)
    gl.depthMask(false)
    gl.drawArrays(gl.LINES, 0, mesh.edgeVertexCount)
    gl.depthMask(true)
  }

  function draw(frame: ObservatoryFrame) {
    const r = resources
    if (!r || lost || disposed) return
    const ratio = resize()
    const { width, height } = canvas
    const { eye, distance, viewProjection } = observatoryCamera(frame, width / height)
    // Farthest first, so a nearer structure is never overdrawn by one behind it.
    const sculptures = orrerySculptures(lead, frame.time)
      .sort((left, right) => modelDistance(right.model, eye) - modelDistance(left.model, eye))
    const leadModel = sculptures.find(sculpture => sculpture.lead)!.model
    const centre = projectWorldPoint([leadModel[12], leadModel[13], leadModel[14]], viewProjection, width, height)
    const edgeFade: [number, number] = [distance - 1.2, distance + 3.2]

    gl.viewport(0, 0, width, height)
    gl.clearColor(abyss[0], abyss[1], abyss[2], 1)
    gl.clearDepth(1)
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT)
    gl.enable(gl.BLEND)
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
    gl.disable(gl.CULL_FACE)

    gl.disable(gl.DEPTH_TEST)
    gl.useProgram(r.sky.program)
    gl.uniform2f(r.sky.uniform('uHalo'), centre.x / width, 1 - centre.y / height)
    gl.uniform1f(r.sky.uniform('uAspect'), width / height)
    gl.bindVertexArray(r.skyArray)
    gl.drawArrays(gl.TRIANGLES, 0, 3)

    gl.useProgram(r.stars.program)
    gl.uniformMatrix4fv(r.stars.uniform('uViewProj'), false, viewProjection)
    gl.uniformMatrix4fv(r.stars.uniform('uModel'), false, constellationModel(frame.time))
    gl.uniform1f(r.stars.uniform('uPixelRatio'), ratio)
    gl.uniform1f(r.stars.uniform('uTime'), frame.time)
    gl.bindVertexArray(r.starArray)
    gl.drawArrays(gl.POINTS, 0, r.starTotal)

    // The deck only blends over the sky; the mirrored structures then show through it.
    gl.useProgram(r.floor.program)
    gl.uniformMatrix4fv(r.floor.uniform('uViewProj'), false, viewProjection)
    gl.uniform3fv(r.floor.uniform('uEye'), eye)
    gl.uniform1f(r.floor.uniform('uTime'), frame.time)
    gl.bindVertexArray(r.floorArray)
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)

    gl.enable(gl.DEPTH_TEST)
    gl.depthFunc(gl.LEQUAL)
    for (const sculpture of sculptures) drawSculpture(r, viewProjection, eye, edgeFade, sculpture, true)
    gl.clear(gl.DEPTH_BUFFER_BIT)
    for (const sculpture of sculptures) drawSculpture(r, viewProjection, eye, edgeFade, sculpture, false)
    gl.bindVertexArray(null)
  }

  function contextLost(event: Event) {
    event.preventDefault()
    lost = true
    resources = null
  }

  function contextRestored() {
    resources = createResources(gl, lead)
    if (!resources) {
      onUnavailable()
      return
    }
    lost = false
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
