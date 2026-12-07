# 三维数学观测台与空间视觉升级：架构与设计说明

[English](architecture-3d-visual-upgrade.md) · **简体中文**

本文档承接[全站品牌审计与战略方案](brand-audit-and-strategy.zh.md)与[路线图 #323](https://github.com/the-omega-institute/lean4human/issues/323)，在完整保留 Lean4Human **Archival Obsidian & Engraved Gold（档案黑曜石与铭刻鎏金）** 配色的前提下，借鉴 [`live.trureturing.org`](https://live.trureturing.org/) 的零依赖三维空间观测台美学，并直接引入 `~/trureturing-books` 中的真实数学结构，定义端到端的几何内核、双通道渲染器、交互规范与全站视觉层次升级方案。

---

## 1. 设计目标与工程约束

1. **保留原品牌配色，升级空间质感**：保持既有核心色值（`#0b0c0f` 黑曜石底、`#13151a` 面板、`#e7c278` / `#d4a24c` 铭刻鎏金、`#6cd4a0` 证明绿、`#80b9fa` 否证蓝），将界面从平面二维卡片升级为具有景深、磨砂黑曜石玻璃顶栏、天球子午暗纹、顶部高光棱线与细角标刻度的数学观测台。
2. **引入真实数学结构，拒绝装饰性假几何**：全部 4 组三维模型均直接源自 `~/trureturing-books` 中的真实参数方程与多面体构造，并在观测台抬头如实标注数学记号与书籍出处。
3. **零新增重型 3D npm 依赖**：不引入数百 KB 的第三方 3D 框架；采用纯 TypeScript 几何内核 + 零依赖 WebGL2（`#version 300 es`）着色器 + 自动 Canvas2D 画家算法降级路径，将增量体积控制在极低水平。
4. **严格的性能与无障碍边界**：
   - `IntersectionObserver` 监测视口，滚出屏幕即暂停 `requestAnimationFrame`；
   - `document.visibilitychange` 在标签页隐藏时休眠渲染循环；
   - `prefers-reduced-motion: reduce` 默认渲染静止高清首帧，仍保留手动拖拽与结构切换；
   - 完整处理 `webglcontextlost` / `webglcontextrestored` 与卸载 GPU 资源释放；无 WebGL2 环境无缝切至 Canvas2D，零黑屏、零报错。

---

## 2. 真实数学结构清单（源自 `~/trureturing-books`）

| 标识 | 数学结构 | 记号 | 来源模块（`~/trureturing-books`） | 叙事隐喻与落位 |
| --- | --- | --- | --- | --- |
| `hopf` | Clifford–Hopf 纤维丛（三股立体投影斜角纤维带 + 黄金克利福德环面核） | $S^3 \to S^2$ | `quantum-geometry/viz/taiji-clifford-hopf-hexagram-fractran-sandbox`（Ch.38 §38.18） | 离线 Lean 内核试金的拓扑不变量；首页观测台展柜默认模型 |
| `arc-cell` | 极小圆弧测地体与黄金二十面体骨架（球面测地三角壳层） | $\mathcal{B}_\Omega \cdot S^2$ | `quantum-geometry/viz/clifford-monad-tiling-sandbox` 与 `spherical-trihedron-cell` | 冻结的公开命题矿脉与刚性边界；观测台可切换标本 |
| `klein` | 8 字克莱因—莫比乌斯浸入曲面（不可定向流形与经纬测地线） | $F_8(u, v)$ | `quantum-geometry/viz/taiji-klein-mobius-reflux-sandbox` | 证明 $P$ 与否证 $\neg P$ 的对偶；故事页 Hero 默认雕塑 |
| `golden-breath` | 黄金谐波球与 $\mathrm{Cl}(3,0)$ 反射格雷码立方 | $\mathrm{Cl}(3,0) \cdot \varphi$ | `quantum-geometry/viz/blade-multiplication` 与 `auric-trivalent-gold-observer-focus-sandbox` | 黄金比例谐波与离散发现账本；观测台可切换标本 |

---

## 3. 分层架构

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

## 4. 全站空间质感升级

- **磨砂黑曜石吸顶导航（`navigation.css`）**：半透明磨砂玻璃背景配微弱底部高光与鎏金导航激活微光，滚动经过 3D 观测台与长列表时层次分明。
- **博物馆展柜式首页 Hero（`home.css`、`HomePage.tsx`）**：右侧将无遮挡的 3D 数学观测台穹顶与原有的实时 `@discoverer` 鎏金首证铭牌底座融为一体，既突出三维空间奇观，又保持首证发现者署名稳居首屏。
- **全站卡片与景深统一（`theme.css`、`styles.css`、`inscription.css`、`agentQuickstart.css`、`story.css`、`problems.css`、`leaderboard.css`）**：在既有色板基础上补充微弱顶部棱光（`--specular-top` / `--specular-gold`）、立体阴影与深空天球子午暗纹，完整保留高对比度可读性与既有筛选栏/账本条布局效率。

---

## 5. 验收与门禁

- **几何与数学单测**：`web/src/mathModels.test.ts` 接入 `npm --prefix web test`，校验全部 4 组高/低精度模型的有限性、单位法向、非空折痕边、归一化包围球半径、星座确定性与矩阵投影不变量。
- **双路径实机验证**：在本地真实 Chrome 中同时验证 WebGL2 路径、WebGL 禁用后的 Canvas2D 自动降级路径、`prefers-reduced-motion: reduce` 静态路径，以及 1440px 桌面端与 390px 移动端零控制台错误、零页面异常、零横向溢出。
- **全仓门禁**：完整通过 `mise exec -- chrono-harness check`、`browser_policy.sh`、Web 构建与单测，并在合入 `dev` 部署生产后对线上页面进行截图目视验收。
