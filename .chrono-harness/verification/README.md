# Verification

**English** · [简体中文](README.zh.md)

Maintainers install the selected tools with `mise run harness-setup`. The upstream template verifies installation. [Setup instructions](../USAGE.md)

## Browser decisions

The web test plan runs `verify.browser-policy`. Verus checks `browser_policy.rs` with both strict flags and compiles it. The executable emits one result for every combination of the Boolean facts for each decision. The JavaScript driver imports the same `web/src/browserPolicy.ts` functions as the portal and checks each result, rejected outcomes included. It requires every exported decision and every input combination exactly once.

The router supplies recognized locales, page membership and URL normalization. The assistant supplies the current host, personal grant and session subject. The permission editor supplies session state, draft validity, edits and save state. Browser APIs, identity observations, React effects, rendering and asynchronous delivery are integration boundaries. The web tests exercise concrete URLs, account tool calls and server response shapes.

Lean4Human also checks the headings and links shown for proofs and disproofs, reference existence and tag annotations. The API supplies the statement status and references. For example, the details page hides contribution evidence when an unproved record still contains a contribution.

The appearance decision accepts a deployment only with its registered layout and theme, a normalized name, a Boolean or absent assistant flag, and a valid optional service description. The API uses the Verus-checked functions in `api/src/config_policy.rs` after Serde parses the site-specific enums and environment values. The server trims the name, enables the assistant by default, and selects direct or complete catalog service settings. JSON, Unicode, regular expression and environment parsing are inputs to these contracts. The formula picker matches the problem, target, baseline and digest against the problem detail before presenting LaTeX.
