# Brand Storytelling & Discoverer Inscription Architecture

**English** · [简体中文](architecture-brand-story.zh.md)

This document pairs with the [Brand Audit, Strategy & Narrative Blueprint](brand-audit-and-strategy.md) to define the end-to-end requirements, backend data contracts, frontend information architecture, upstream template fix, and verification gates for bringing Lean4Human's brand story ("mathematical discovery is prospecting for gold; every verified proof permanently inscribes its discoverer's name") to life across the entire portal.

---

## 1. Objectives & Boundaries

### Objectives

1. **Tell the story within five seconds:** Visitors immediately grasp what Lean4Human stands for—frozen open propositions as public veins, offline Lean kernel verification as an incorruptible assay, and permanent discoverer inscription on the ledger.
2. **Elevate discoverer attribution to first-class prominence:** Surface the first verified prover/disprover (`@login`, verified date, short commit SHA, PR, CI run) on the Homepage Inscription Specimen, Homepage Inscribed Discoveries, Catalog rows, Problem Detail Inscription Plaque, Contribution page, and Account Center.
3. **Ground every claim in live verified receipts:** Zero invented metrics; all homepage telemetry and featured discoveries read directly from trusted MongoDB receipts while strictly preserving the literature-vs-Lean honesty rules in [PRD-problem-context.zh.md](PRD-problem-context.zh.md).
4. **Fix the upstream narrative break:** Update `the-omega-institute/lean4human-prover-template`'s bilingual `README.md` so every newly provisioned topic repository communicates the live first-verifier attribution and topic-maintainer rule (`#133`) and links back to the Lean4Human portal.

### Non-Goals & Concurrency Isolation

- Preserve all Lean verification invariants, frozen `Target.lean` bytes, publication review gates, and GitHub App auto-merge security rules.
- Remain orthogonal to the in-flight leaderboard PR (`#255` / `#252`): introduce dedicated `/en/story` and `/zh/story` routes, `/api/v1/problems/overview`, and an optional backwards-compatible `inscription` field on existing problem responses.
- Preserve PR `#251`'s detail-page voting (`DetailVote`) and seven-category icon taxonomy (`CategoryIcon` / `TagIcon`), harmonizing their colors with the Archival Obsidian & Engraved Gold palette.

---

## 2. System Architecture

```text
+------------------------------------------------------------------------------+
|  Browser SPA (React + TypeScript · Archival Obsidian & Engraved Gold Theme)  |
|                                                                              |
|  Header: [BrandMark Lean4Human] [Home] [Problems] [Story]  [Lang] [Account]  |
|                                                                              |
|  1. Home (/{locale}/)                                                        |
|     - Hero Masthead + Live Inscription Specimen (backed by inscription)      |
|     - Catalog ledger bar (GET /api/v1/problems/overview, 10m materialized view)|
|     - 3-Step Discovery Journey (Stake -> Lean Assay -> Permanent Name)       |
|     - Hot Frontier Veins (/api/v1/problems/hot Actor + Vote)                 |
|     - Inscribed Discoveries Gallery (proved/disproved + @discoverer plaque)  |
|                                                                              |
|  2. Story (/{locale}/story)                                                  |
|     - Manifesto + Metaphor & Honesty Boundary + Trust Chain Diagram          |
|     - Live Inscribed Discoveries Showcase + CTA to Open Veins                |
|                                                                              |
|  3. Catalog, Detail, Contribute & Account                                    |
|     - Catalog Row: Settled rows display compact "@author" inscription badge  |
|     - Detail Header: Discovery Inscription Plaque (settled) or Unclaimed     |
|       Vein callout (unproved) alongside DetailVote                           |
|     - Contribute Page: Clear first-verifier inscription & maintainer rules   |
|     - Account Page: Bind GitHub to claim your inscribed discoveries          |
+--------------------------------------+---------------------------------------+
                                       | Same-origin JSON (/api/v1/...)
                                       v
+------------------------------------------------------------------------------+
|  Rust Axum API (api/src/problems.rs, api/src/proofs.rs, catalog_policy.rs)   |
|                                                                              |
|  - with_accepted_solution() projects _id (UTC verifiedAt), verdict, proofSha, |
|    pullRequestNumber, runId, runAttempt, runUrl, author { githubId, login }  |
|  - GET /api/v1/problems          -> ProblemSummary (+ optional inscription)  |
|  - GET /api/v1/problems/{id}     -> ProblemDetail  (+ optional inscription)  |
|  - GET /api/v1/problems/overview -> catalogSnapshots / overview / published  |
|  - GET /api/v1/problems/tags|subjects -> CatalogTaxonomyBoard (Kameo Actor)  |
|  - GET /api/v1/problems/hot      -> HotProblemsBoard (Kameo Actor + Vote)    |
|  - Verus policies: api/src/catalog_policy.rs & browser_policy.rs             |
+--------------------------------------+---------------------------------------+
                                       | ReadConcern::majority()
                                       v
+------------------------------------------------------------------------------+
|  MongoDB                                                                     |
|  - proofProblems (stage="ready", proofDecision, acceptedSolution, repository) |
|  - proofRecords  (_id -> UTC verifiedAt, verdict, proofSha, PR, run, author) |
|  - catalogSnapshots (_id="overview", published counts and read time)         |
+------------------------------------------------------------------------------+

+------------------------------------------------------------------------------+
|  Upstream: the-omega-institute/lean4human-prover-template (README.md)        |
|  - Documents first-verified-proof inscription & topic-maintainer ownership   |
|  - Links back to Lean4Human portal & aligns brand casing                     |
+------------------------------------------------------------------------------+
```

---

## 3. Root Cause & API Data Contracts

### Root Cause

`proofDecision` supplies the catalog verdict from the deciding CI receipt. The existing `acceptedSolution` projection identifies the first verified proof or disproof to land on protected `main`. Showing the PR author, proof SHA, CI run and receipt timestamp from that same accepted proof links the inscription to the landed solution.

### Backwards-Compatible Extensions

1. **Optional `inscription: Option<ProofInscription>` on `ProblemSummary` and `ProblemDetail`:**
   - Exposed for settled problems with a valid repository URL and a verified `acceptedSolution` receipt. While merge evidence or author identity is pending, the field is omitted and the verification history remains available.
   - Fields: `verdict` (`proved` | `disproved`), `proofSha`, `commitUrl`, `pullRequestNumber`, `pullRequestUrl`, `runId`, `runAttempt`, `runUrl`, `author` (`{ githubId, login } | null`), and `verifiedAt` (UTC RFC3339 derived from `proofRecords._id.timestamp()`).
2. **`GET /api/v1/problems/overview` (`CatalogOverview` materialized view)**
   - Rejects unknown query parameters with HTTP `400 invalid_catalog_query`.
   - Each API replica reads the same published MongoDB document by primary key. The response contains `{ updatedAt, totalProblems, unprovedProblems, provedProblems, disprovedProblems, inscribedDiscoverers }`. A failed refresh preserves the last publication and its original time. The endpoint returns HTTP 503 before the first publication or when the read fails. [Ledger publication and recovery](architecture.md#publishing-the-catalog-ledger)
   - `with_proof_decision()` supplies status counts. `inscribedDiscoverers` deduplicates the GitHub IDs of discoverers whose accepted proofs qualify for public inscriptions and links directly to `/{locale}/leaderboard` from the catalog ledger bar.
3. **Verus Policy Proofs:**
   - `api/src/catalog_policy.rs`: verified pure helpers covering `inscription` exposure eligibility and overview total consistency.
   - `.chrono-harness/verification/browser_policy.rs` & `web/src/browserPolicy.ts`: `inscription_display(settled, has_inscription, has_author) -> Hidden | CommitOnly | Named`.

---

## 4. Upstream Fix (`the-omega-institute/lean4human-prover-template`)

Every generated Lean4Human topic repository concatenates the upstream template's `README.md`. Updating both the English and Simplified Chinese sections of `the-omega-institute/lean4human-prover-template/README.md` via an upstream Issue + PR ensures:
- Consistent `Lean4Human` brand casing;
- Clear explanation of the live first-verifier attribution and topic-maintainer ownership rule (`#133`);
- Direct portal links back to the bilingual Lean4Human catalog.

---

## 5. Roadmap Breakdown & Verification Gates

1. **Sub-issue 1 — Brand Audit, Strategy, Story & Architecture Docs** (`docs/`, `README*.md`, `spec/catalog.*`, `FILEMAP.json`).
2. **Sub-issue 2 — Upstream Prover Template Attribution & Brand Link Fix** (`the-omega-institute/lean4human-prover-template` Issue + PR + CI).
3. **Sub-issue 3 — Discovery Inscription & Ledger Overview API** (`api/src/proofs.rs`, `problems.rs`, `catalog_policy.rs`, OpenAPI, Rust unit + MongoDB integration + Verus verification).
4. **Sub-issue 4 — Brand Visual Identity, Storytelling Homepage, `/story` Page & Site-Wide Inscription UI** (`web/` theme, BrandMark, favicon/index metadata, HomePage, StoryPage, Catalog/Detail/Contribute/Account inscription plaques, bilingual copy, web tests, `verify.browser-policy`, headless browser inspection).
5. **Sub-issue 5 — Integration Landing, Live Rollout Verification & Issue Closure** (full `mise exec -- chrono-harness check`, PR into `dev`, CI green, post-merge verification, check off and close all sub-issues and roadmap issue).
