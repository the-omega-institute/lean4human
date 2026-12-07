# 3D Mathematical Observatory & Spatial Visual Upgrade Architecture

**English** · [简体中文](architecture-3d-visual-upgrade.zh.md)

This document extends the [Brand Audit, Strategy & Narrative Blueprint](brand-audit-and-strategy.md) under [Roadmap #323](https://github.com/the-omega-institute/lean4human/issues/323) and [Ambient Backdrop Redesign #335](https://github.com/the-omega-institute/lean4human/issues/335). It preserves Lean4Human's **Archival Obsidian & Engraved Gold** palette (`#0b0c0f`, `#13151a`, `#e7c278`, `#d4a24c`, `#6cd4a0`, `#80b9fa`) while rendering four authentic 3D mathematical structures extracted from `~/trureturing-books` directly inside a full-bleed, zero-chrome atmospheric Hero background inspired by [`live.trureturing.org`](https://live.trureturing.org/).

---

## 1. Objectives & Engineering Constraints

1. **Preserve palette, place 3D directly in the background:** Keep the obsidian-and-gold color identity untouched while embedding the 3D mathematical orrery directly into the full-bleed Home and Story Hero background—melting into `#0b0c0f` on every edge with zero card box, zero border frame, zero corner reticles, and zero HUD text.
2. **Pure visual elevation with zero manual controls:** All 4 mathematical manifolds come from verified parametric and polyhedral constructions in `~/trureturing-books`, choreographed automatically (one central lead sculpture + three outer orbital companions) rather than presented as a specimen picker widget—no manual 01–04 tabs, no calm/reset buttons, no coordinate readouts, and no drag hints.
3. **Streamlined first screen:** Retire the Hero `HeroInscriptionPlate` card so the headline, primary CTAs, live Catalog Ledger (`LedgerTelemetry`), and one-paste AI Quickstart (`AgentQuickstart`) own the opening viewport. Verified discoverer inscriptions remain in the lower Home examples rail, Story evidence gallery, catalog rows, and problem detail pages.
4. **Zero heavy 3D npm dependencies & strict performance guards:**
   - Pure TypeScript geometry kernel + zero-dependency WebGL2 (`#version 300 es`) shader + automatic Canvas2D painter's-algorithm fallback;
   - `aria-hidden="true"` and `pointer-events: none` so the background never blocks scrolling or clicks, paired with ultra-subtle passive `window` pointer parallax on desktop fine pointers;
   - `IntersectionObserver` pauses `requestAnimationFrame` offscreen; `document.visibilitychange` pauses rendering when the tab is hidden;
   - `prefers-reduced-motion: reduce` paints a complete static opening frame with zero orbital motion and zero parallax;
   - Graceful `webglcontextlost` / `webglcontextrestored` handling, complete GPU resource disposal on unmount, and transparent Canvas2D fallback when WebGL2 is unavailable.

---

## 2. Four-Structure Mathematical Orrery (from `~/trureturing-books`)

| ID | Structure | Notation | Source (`~/trureturing-books`) | Orrery Role |
| --- | --- | --- | --- | --- |
| `hopf` | Clifford–Hopf Fibration (three beveled stereographic fiber bands + golden Clifford core) | $S^3 \to S^2$ | `quantum-geometry/viz/taiji-clifford-hopf-hexagram-fractran-sandbox` (Ch.38 §38.18) | Homepage Hero central lead; Story outer companion |
| `arc-cell` | Minimal Arc Geodesic Solid & Golden Icosahedral Cage | $\mathcal{B}_\Omega \cdot S^2$ | `quantum-geometry/viz/clifford-monad-tiling-sandbox` & `spherical-trihedron-cell` | Outer astrolabe orbital companion (low-detail mesh) |
| `klein` | Figure-8 Klein–Möbius Immersion (non-orientable manifold + geodesic grid) | $F_8(u, v)$ | `quantum-geometry/viz/taiji-klein-mobius-reflux-sandbox` | Story Hero central lead; Homepage outer companion |
| `golden-breath` | Golden-Breath Harmonic Sphere & $\mathrm{Cl}(3,0)$ Gray-Cycle Cube | $\mathrm{Cl}(3,0) \cdot \varphi$ | `quantum-geometry/viz/blade-multiplication` & `auric-trivalent-gold-observer-focus-sandbox` | Outer astrolabe orbital companion (low-detail mesh) |

---

## 3. Layered Architecture

```text
web/src/mathModels.ts (+ mathModels.test.ts)
  |  Pure TS, zero DOM/GL deps:
  |  - 4 authentic parametric/polyhedral generators (high & low detail)
  |  - Deterministic seeded constellation field
  |  - Mat4 perspective (with optical ndcShiftX) / lookAt / rotateY / orbit camera / projection
  |
  +---> web/src/observatoryGl.ts (WebGL2 #version 300 es)
  |       - Full-bleed 4-structure Obsidian & Gold mathematical orrery
  |       - Central high-detail lead sculpture + 3 low-detail orbital companions + floor reflections
  |       - Anti-aliased 72-tick reflective obsidian astrolabe floor + golden pulse wave + starfield
  |       - Optical frustum shift placing focal sculpture in desktop right expanse while edge-fading to #0b0c0f
  |
  +---> web/src/observatoryCanvas.ts (Automatic Canvas2D Fallback)
  |       - Same 4-structure low-detail orrery, optical shift, depth-sorted faces & crease lines
  |
  +---> web/src/MathObservatory3D.tsx (+ observatory3d.css)
          - Pure ambient background layer (aria-hidden="true", pointer-events: none, zero buttons/HUD)
          - Autonomous gentle orbit + subtle passive window pointer parallax
          - IntersectionObserver + visibilitychange + prefers-reduced-motion guards
          - Mounted directly as full-bleed Hero backdrop in:
              1) HomePage.tsx  (.home-hero: leadSpecimen="hopf")
              2) StoryPage.tsx (.story-hero: leadSpecimen="klein")
```

---

## 4. Site-Wide Spatial Polish & Verification Gates

- **Full-bleed ambient 3D Hero (`home.css`, `HomePage.tsx`, `story.css`, `StoryPage.tsx`):** Dissolves boxed vitrine frames and removes the Homepage Hero `HeroInscriptionPlate`, letting typography float cleanly over a soft obsidian directional scrim with AAA legibility while lifting the live Catalog Ledger and AI Quickstart into prime view.
- **Frosted sticky topbar (`navigation.css`):** Translucent smoked obsidian glass with subtle gold specular hairline and active nav glow.
- **Cohesive surface elevation:** Subtle top specular edges (`--specular-top` / `--specular-gold`), deep ambient shadows, and retired dead blueprint/HUD styles and unused i18n keys.
- **Verification:** Pure geometry & matrix tests in `web/src/mathModels.test.ts`, full `npm --prefix web test` & `build`, `browser_policy.sh`, `mise exec -- chrono-harness check`, and Playwright `chromium_headless_shell` visual checks covering WebGL2, WebGL-disabled Canvas2D fallback, `prefers-reduced-motion`, 1440px desktop, and 390px mobile.
