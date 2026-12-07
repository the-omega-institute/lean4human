# 三维数学观测台与空间视觉升级：架构与设计说明

[English](architecture-3d-visual-upgrade.md) · **简体中文**

本文档承接[全站品牌审计与战略方案](brand-audit-and-strategy.zh.md)、[路线图 #323](https://github.com/the-omega-institute/lean4human/issues/323)与[背景重塑 #335](https://github.com/the-omega-institute/lean4human/issues/335)，在完整保留 Lean4Human **Archival Obsidian & Engraved Gold（档案黑曜石与铭刻鎏金）** 配色的前提下，借鉴 [`live.trureturing.org`](https://live.trureturing.org/) 的零依赖三维空间美学，直接以 `~/trureturing-books` 中的四组真实数学结构构建全幅、零控件的环境背景星象仪，用于纯粹的视觉空间纵深提升。

---

## 1. 设计目标与工程约束

1. **保留原品牌配色，升级空间质感**：保持既有核心色值（`#0b0c0f` 黑曜石底、`#13151a` 面板、`#e7c278` / `#d4a24c` 铭刻鎏金、`#6cd4a0` 证明绿、`#80b9fa` 否证蓝），让三维星象仪直接融入首页与故事页 Hero 的黑曜石全幅背景，四周自然溶入 `#0b0c0f`，无展柜外框、无边线、无角标或 HUD 文本遮挡。
2. **纯粹视觉提升，零手动选择控件**：全部 4 组三维模型均直接源自 `~/trureturing-books` 中的真实参数方程与多面体构造，但不把 Hero 做成结构科普卡片，也不要求访客手动点击切换 `01..04` 模型、开关旋转或查看坐标读数；改为自动编排的中心主结构 + 外环三组缓慢公转卫星结构。
3. **聚焦核心信息，移除首屏首证卡片**：从首页 Hero 移除原有的 `HeroInscriptionPlate` 单题铭牌，让首屏标题、核心行动按钮、实时「命题账本」与「AI 一键参与」成为视觉焦点；已结题铭牌与发现者署名保留在下方「铭刻发现」、故事页「账本上的实证」、题库与题目详情页。
4. **零新增重型 3D npm 依赖与严格性能边界**：
   - 纯 TypeScript 几何内核 + 零依赖 WebGL2（`#version 300 es`）着色器 + 自动 Canvas2D 画家算法降级路径；
   - `pointer-events: none` 与 `aria-hidden="true"`，永不拦截页面滚动、文本选择或按钮点击，仅在桌面细指针下响应极轻量的被动视差；
   - `IntersectionObserver` 在 Hero 滚出视口时暂停 `requestAnimationFrame`；`document.visibilitychange` 在标签页隐藏时休眠；
   - `prefers-reduced-motion: reduce` 渲染静止高清开场画面，关闭公转与指针视差；
   - 完整处理 `webglcontextlost` / `webglcontextrestored` 与卸载 GPU 资源释放；无 WebGL2 环境无缝切至 Canvas2D，零黑屏、零报错。

---

## 2. 四组数学结构星象仪编排（源自 `~/trureturing-books`）

| 标识 | 数学结构 | 记号 | 来源模块（`~/trureturing-books`） | 星象仪角色 |
| --- | --- | --- | --- | --- |
| `hopf` | Clifford–Hopf 纤维丛（三股立体投影斜角纤维带 + 黄金克利福德环面核） | $S^3 \to S^2$ | `quantum-geometry/viz/taiji-clifford-hopf-hexagram-fractran-sandbox`（Ch.38 §38.18） | 首页 Hero 中心主结构；故事页外环卫星 |
| `arc-cell` | 极小圆弧测地体与黄金二十面体骨架（球面测地三角壳层） | $\mathcal{B}_\Omega \cdot S^2$ | `quantum-geometry/viz/clifford-monad-tiling-sandbox` 与 `spherical-trihedron-cell` | 外环缓慢公转结构（低模并行渲染） |
| `klein` | 8 字克莱因—莫比乌斯浸入曲面（不可定向流形与经纬测地线） | $F_8(u, v)$ | `quantum-geometry/viz/taiji-klein-mobius-reflux-sandbox` | 故事页 Hero 中心主结构；首页外环卫星 |
| `golden-breath` | 黄金谐波球与 $\mathrm{Cl}(3,0)$ 反射格雷码立方 | $\mathrm{Cl}(3,0) \cdot \varphi$ | `quantum-geometry/viz/blade-multiplication` 与 `auric-trivalent-gold-observer-focus-sandbox` | 外环缓慢公转结构（低模并行渲染） |

---

## 3. 分层架构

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

## 4. 全站空间质感与首屏层次

- **全幅黑曜石 3D 背景 Hero（`home.css`、`HomePage.tsx`、`story.css`、`StoryPage.tsx`）**：取消展柜外框与首页首屏单题铭牌，让主标题与行动按钮直接浮于深邃柔和的暗金背景遮罩之上；桌面端通过透视光心偏移将星象仪构图落在右侧开放空间，文字对比度保持 AAA 级；紧随其后的实时「命题账本」与「AI 一键参与」顺势上提至黄金可视区。
- **磨砂黑曜石吸顶导航（`navigation.css`）**：半透明磨砂玻璃背景配微弱底部高光与鎏金导航激活微光，滚动经过 3D 背景与长列表时层次分明。
- **全站卡片与景深统一（`theme.css`、`styles.css`、`inscription.css`、`agentQuickstart.css`、`problems.css`、`leaderboard.css`）**：保持微弱顶部棱光（`--specular-top` / `--specular-gold`）与立体阴影，同时清理无用的 `HeroInscriptionPlate` / `Blueprint` 组件样式及未引用多语言文案。

---

## 5. 验收与门禁

- **几何与数学单测**：`web/src/mathModels.test.ts` 接入 `npm --prefix web test`，校验全部 4 组高/低精度模型的有限性、单位法向、非空折痕边、归一化包围球半径、星座确定性与矩阵投影（含光学偏移）不变量。
- **双路径实机验证**：在本地与线上环境使用 Playwright `chromium_headless_shell` 验证 WebGL2 路径、WebGL 禁用后的 Canvas2D 自动降级路径、`prefers-reduced-motion: reduce` 静态路径、无手动控件/无首屏首证卡，以及 1440px 桌面端与 390px 移动端零控制台错误、零页面异常、零横向溢出。
- **全仓门禁**：完整通过 `mise exec -- chrono-harness check`、`browser_policy.sh`、Web 构建与单测，并在合入 `dev` 部署生产后对线上页面进行截图目视验收。
