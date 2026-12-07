# 3D Mathematical Observatory & Spatial Visual Upgrade Architecture

**English** · [简体中文](architecture-3d-visual-upgrade.zh.md)

This document extends the [Brand Audit, Strategy & Narrative Blueprint](brand-audit-and-strategy.md) under [Roadmap #323](https://github.com/the-omega-institute/lean4human/issues/323). It preserves Lean4Human's **Archival Obsidian & Engraved Gold** palette (`#0b0c0f`, `#13151a`, `#e7c278`, `#d4a24c`, `#6cd4a0`, `#80b9fa`) while elevating the portal with the spatial observatory depth of [`live.trureturing.org`](https://live.trureturing.org/) and four authentic 3D mathematical structures extracted from `~/trureturing-books`.

---

## 1. Objectives & Engineering Constraints

1. **Preserve palette, elevate spatial craft:** Keep the existing obsidian-and-gold color identity untouched while introducing atmospheric celestial meridian depth, a frosted-glass sticky topbar, specular top-rim hairlines, corner reticles, and tactile elevation across every page.
2. **Authentic mathematical structures only:** Every 3D sculpture comes directly from verified parametric surfaces and polyhedral constructions in `~/trureturing-books`, displaying its real mathematical notation and book provenance.
3. **Zero heavy 3D npm dependencies:** Rather than adding a multi-hundred-kilobyte external 3D library, implement a pure TypeScript geometry kernel paired with a zero-dependency WebGL2 (`#version 300 es`) engine and an automatic Canvas2D painter's-algorithm fallback.
4. **Strict performance and accessibility guards:**
   - `IntersectionObserver` pauses `requestAnimationFrame` whenever a viewport leaves the screen;
   - `document.visibilitychange` pauses rendering while the browser tab is hidden;
   - `prefers-reduced-motion: reduce` renders a crisp static opening frame without auto-orbit while preserving manual drag and specimen switching;
   - Graceful `webglcontextlost` / `webglcontextrestored` handling, complete GPU resource disposal on unmount, and transparent Canvas2D fallback when WebGL2 is unavailable.

---

## 2. Authentic Mathematical Structures (from `~/trureturing-books`)

| ID | Structure | Notation | Source (`~/trureturing-books`) | Role in Lean4Human |
| --- | --- | --- | --- | --- |
| `hopf` | Clifford–Hopf Fibration (three beveled stereographic fiber bands + golden Clifford core) | $S^3 \to S^2$ | `quantum-geometry/viz/taiji-clifford-hopf-hexagram-fractran-sandbox` (Ch.38 §38.18) | Topological invariance of offline Lean kernel verification; default Homepage vitrine sculpture |
| `arc-cell` | Minimal Arc Geodesic Solid & Golden Icosahedral Cage | $\mathcal{B}_\Omega \cdot S^2$ | `quantum-geometry/viz/clifford-monad-tiling-sandbox` & `spherical-trihedron-cell` | Frozen proposition target and rigid boundary; selectable observatory specimen |
| `klein` | Figure-8 Klein–Möbius Immersion (non-orientable manifold + geodesic grid) | $F_8(u, v)$ | `quantum-geometry/viz/taiji-klein-mobius-reflux-sandbox` | Duality of proof $P$ and disproof $\neg P$; default Story Page hero monument |
| `golden-breath` | Golden-Breath Harmonic Sphere & $\mathrm{Cl}(3,0)$ Gray-Cycle Cube | $\mathrm{Cl}(3,0) \cdot \varphi$ | `quantum-geometry/viz/blade-multiplication` & `auric-trivalent-gold-observer-focus-sandbox` | Golden-ratio harmonics and discrete discovery ledger; selectable observatory specimen |

---

## 3. Layered Architecture

```text
web/src/mathModels.ts (+ mathModels.test.ts)
  |  Pure TS, zero DOM/GL deps:
  |  - 4 authentic parametric/polyhedral generators (high & low detail)
  |  - Deterministic seeded constellation field
  |  - Mat4 perspective / lookAt / rotateY / orbit camera / world-to-screen projection
  |
  +---> web/src/observatoryGl.ts (WebGL2 #version 300 es)
  |       - Obsidian-glass & burnished-gold double-sided shader (Fresnel rim + Blinn-Phong)
  |       - Sharp crease-edge GL_LINES pass with polygonOffset
  |       - Anti-aliased 72-tick reflective obsidian astrolabe floor + golden pulse wave
  |       - Ambient proof constellation GL_POINTS
  |
  +---> web/src/observatoryCanvas.ts (Automatic Canvas2D Fallback)
  |       - Depth-sorted painter's-algorithm faces + crease wireframes + projected astrolabe
  |
  +---> web/src/MathObservatory3D.tsx (+ observatory3d.css)
          - Pointer drag-to-orbit with inertia damping, dbl-click reset, Calm toggle
          - 4-specimen selector, live AZ/EL telemetry, formula & book provenance
          - IntersectionObserver + visibilitychange + prefers-reduced-motion guards
          - Mounted in:
              1) HomePage.tsx  (.home-vitrine: 3D Observatory Dome + HeroInscriptionPlate base)
              2) StoryPage.tsx (.story-monument: Interactive 3D Hero Monument)
```

---

## 4. Site-Wide Spatial Polish & Verification Gates

- **Frosted sticky topbar (`navigation.css`):** Translucent smoked obsidian glass with subtle gold specular hairline and active nav glow.
- **Museum vitrine Homepage Hero (`home.css`, `HomePage.tsx`):** Unifies the interactive 3D mathematical dome directly above the live engraved-gold `@discoverer` inscription pedestal so both shine above the fold.
- **Cohesive surface elevation:** Subtle top specular edges (`--specular-top` / `--specular-gold`), deep ambient shadows, and whisper-quiet celestial meridian watermarks across `/`, `/problems`, `/leaderboard`, `/story`, and `/account` without compromising WCAG contrast.
- **Verification:** Pure geometry & matrix tests in `web/src/mathModels.test.ts`, full `npm --prefix web test` & `build`, `browser_policy.sh`, `mise exec -- chrono-harness check`, and real headless Chrome visual checks covering WebGL2, WebGL-disabled Canvas2D fallback, `prefers-reduced-motion`, 1440px desktop, and 390px mobile.
