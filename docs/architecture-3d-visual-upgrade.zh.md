# 三维数学观测台与空间视觉升级：架构与设计说明

[English](architecture-3d-visual-upgrade.md) · **简体中文**

本文档承接[全站品牌审计与战略方案](brand-audit-and-strategy.zh.md)、[路线图 #323](https://github.com/the-omega-institute/lean4human/issues/323)与[背景重塑 #335](https://github.com/the-omega-institute/lean4human/issues/335)，在完整保留 Lean4Human **Archival Obsidian & Engraved Gold（档案黑曜石与铭刻鎏金）** 配色的前提下，借鉴 [`live.trureturing.org`](https://live.trureturing.org/) 的零依赖三维空间美学，直接以 `~/trureturing-books` 中的四组真实数学结构构建全幅、零控件的环境背景星象仪，用于纯粹的视觉空间纵深提升。

---

## 1. 设计目标与工程约束

1. **保留原品牌配色，升级空间质感**：保持既有核心色值（`#0b0c0f` 黑曜石底、`#13151a` 面板、`#e7c278` / `#d4a24c` 铭刻鎏金、`#6cd4a0` 证明绿、`#80b9fa` 否证蓝），让三维星象仪直接融入首页与故事页 Hero 的黑曜石全幅背景，四周自然溶入 `#0b0c0f`，无展柜外框、无边线、无角标或 HUD 文本遮挡。
2. **每次展示一个结构。** 源自 `~/trureturing-books` 的四种结构轮流悬于星盘中央。全幅背景没有手动控件或 HUD。
3. **聚焦核心信息，移除首屏首证卡片**：从首页 Hero 移除原有的 `HeroInscriptionPlate` 单题铭牌，让首屏标题、核心行动按钮、实时「命题账本」与「AI 一键参与」成为视觉焦点；已结题铭牌与发现者署名保留在下方「铭刻发现」、故事页「账本上的实证」、题库与题目详情页。
4. **零新增重型 3D npm 依赖与严格性能边界**：
   - 纯 TypeScript 几何内核 + 零依赖 WebGL2（`#version 300 es`）着色器 + 自动 Canvas2D 画家算法降级路径；
   - `pointer-events: none` 与 `aria-hidden="true"`，永不拦截页面滚动、文本选择或按钮点击，仅在桌面细指针下响应极轻量的被动视差；
   - `IntersectionObserver` 在 Hero 滚出视口时暂停 `requestAnimationFrame`；`document.visibilitychange` 在标签页隐藏时休眠；
   - `prefers-reduced-motion: reduce` 显示随机选定的静态首帧，关闭旋转、轮换和指针视差；
   - 完整处理 `webglcontextlost` / `webglcontextrestored` 与卸载 GPU 资源释放；无 WebGL2 环境无缝切至 Canvas2D，零黑屏、零报错。

---

## 2. 数学结构轮换

每次访问用 Fisher–Yates 随机排列四种结构。每轮结束后重新洗牌，下一轮首个结构与上一轮末尾不同。每件主体以完整不透明度展示 14 秒。接下来的 1.6 秒内，当前主体淡出并略微缩小，主体完全消隐时星盘金光达到峰值，随后下一件主体淡入并恢复原尺寸。两种渲染器每帧接收同一个结构及其不透明度、缩放值和星盘脉冲值。[单主体随机轮换 #339](https://github.com/the-omega-institute/lean4human/issues/339)

| 标识 | 数学结构 | 记号 | 来源模块（`~/trureturing-books`） |
| --- | --- | --- | --- |
| `hopf` | Clifford–Hopf 纤维丛（三股立体投影斜角纤维带 + 黄金克利福德环面核） | $S^3 \to S^2$ | `quantum-geometry/viz/taiji-clifford-hopf-hexagram-fractran-sandbox`（Ch.38 §38.18） |
| `arc-cell` | 极小圆弧测地体与黄金二十面体骨架（球面测地三角壳层） | $\mathcal{B}_\Omega \cdot S^2$ | `quantum-geometry/viz/clifford-monad-tiling-sandbox` 与 `spherical-trihedron-cell` |
| `klein` | 8 字克莱因—莫比乌斯浸入曲面（不可定向流形与经纬测地线） | $F_8(u, v)$ | `quantum-geometry/viz/taiji-klein-mobius-reflux-sandbox` |
| `golden-breath` | 黄金谐波球与 $\mathrm{Cl}(3,0)$ 反射格雷码立方 | $\mathrm{Cl}(3,0) \cdot \varphi$ | `quantum-geometry/viz/blade-multiplication` 与 `auric-trivalent-gold-observer-focus-sandbox` |

---

## 3. 分层架构

```text
web/src/mathModels.ts (+ mathModels.test.ts)
  |  纯 TypeScript，不依赖 DOM 或 WebGL
  |  - 四种参数曲面或多面体的高、低精度网格
  |  - shuffleSpecimenCycle 与 sampleSpecimenCycle
  |  - 固定种子的星场与透视投影矩阵（含光心偏移）
  |
  +---> web/src/observatoryGl.ts (WebGL2 #version 300 es)
  |       - 单个高精度结构与星盘倒影
  |       - 72 刻度抗锯齿星盘、过渡金光和星场
  |       - 偏移光心，在桌面端将主体落在右侧留白
  |
  +---> web/src/observatoryCanvas.ts（Canvas2D 后备渲染）
  |       - 单个低精度结构及按深度排序的面与折痕线
  |       - 共用相机、星场与星盘脉冲
  |
  +---> web/src/MathObservatory3D.tsx (+ observatory3d.css)
          - 共用播放时钟、洗牌顺序和被动指针视差
          - IntersectionObserver、visibilitychange 与 prefers-reduced-motion
          - 全幅装饰背景（aria-hidden="true"、pointer-events: none）
              1) HomePage.tsx  (.home-hero)
              2) StoryPage.tsx (.story-hero)
```

---

## 4. 全站空间质感与首屏层次

- **全幅黑曜石 3D 背景 Hero（`home.css`、`HomePage.tsx`、`story.css`、`StoryPage.tsx`）**：取消展柜外框与首页首屏单题铭牌，让主标题与行动按钮直接浮于深邃柔和的暗金背景遮罩之上；桌面端通过透视光心偏移将星象仪构图落在右侧开放空间，文字对比度保持 AAA 级；紧随其后的实时「命题账本」与「AI 一键参与」顺势上提至黄金可视区。
- **磨砂黑曜石吸顶导航（`navigation.css`）**：半透明磨砂玻璃背景配微弱底部高光与鎏金导航激活微光，滚动经过 3D 背景与长列表时层次分明。
- **全站卡片与景深统一（`theme.css`、`styles.css`、`inscription.css`、`agentQuickstart.css`、`problems.css`、`leaderboard.css`）**：保持微弱顶部棱光（`--specular-top` / `--specular-gold`）与立体阴影，同时清理无用的 `HeroInscriptionPlate` / `Blueprint` 组件样式及未引用多语言文案。

---

## 5. 验收与门禁

- `npm --prefix web test` 验证几何、矩阵投影、确定性洗牌、跨轮去重及淡出、消隐和淡入的时序。在 `web` 目录运行 `npx tsc --noEmit` 进行类型检查。
- 双路径目视验收在 1440px 桌面端和 390px 移动端检查 WebGL2 和 Canvas2D 的单主体切换、星盘脉冲、减弱动态效果、离屏和标签页隐藏暂停，以及首屏构图。
- Web 构建、`browser_policy.sh` 和 `mise exec -- chrono-harness check` 执行登记的构建与政策检查。合入 `dev` 并部署后，对线上页面做截图目视验收。
