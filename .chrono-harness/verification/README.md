# Initial setup and verification

**English** · [简体中文](README.zh.md)

Maintainers run `mise run harness-setup` in a new checkout. Copier generates the common installer. The template task uses the bootstrap selected during that installation to bind the current origin and apply any enabled local check retention policy.

| File | Owner and inputs | Consumer and operation |
| --- | --- | --- |
| `template_setup.rs` | The upstream template owns this crate containing the production decisions, independent boundary expectations and generator. | `check.sh` proves and compiles it. The generated files run during normal setup. |
| `../setup.sh` | Generated from that crate. Reads the mise selection locally or the fixed Action executable and recipe in CI. | `harness-setup` runs `prepare-template` and the optional host retention script. |
| `../../.config/mise/conf.d/template-bootstrap.toml` | Generated from the same source. Reads the platform and installation receipt or pinned recipe. | Registers `harness-setup` and supplies the digest for the actual platform. |
| `../check-template-host.sh` | Reads the resulting link, selected mise tool and PR configuration. | The setup job verifies GitHub host binding and reads reminders in template and generated repositories. |
| `../install-tools.sh`, `../template-answers.yml` | Copier release and selected template options. | Setup installs the selected tools and writes a receipt. |
| `../../.config/mise/conf.d/chrono-harness.toml`, `../../.config/mise/conf.d/selected-chrono-harness.toml` | Tool pins, checksums and Copier-generated overrides. | mise installs the tools. The bootstrap task reads the checksum for the actual platform. |
| `check.sh` | Pinned tools, a single source file and three tracked projections. | Upstream CI proves the crate and compares the generated output after real setup and binding checks. |
| `../../.github/workflows/check.yml` | The checked-out repository, origin and platform default branch. | The reusable workflow performs initial setup and host verification. The release workflow includes it in the required PR check. |

Long-term check costs have not been measured. The upstream template runs `sh .chrono-harness/verification/check.sh` after setup. When changing its proof definition, pass `--write` to regenerate the three projections. The check uses Verus `0.2026.04.24.f8e1704`, vstd from the same release and Rust `1.95.0`, with `--no-cheating --no-external-by-default --compile --edition=2021` and `template_setup.rs` as the proof root. Verus and comparison commands report their own results. The command removes temporary compiled output on exit.

mise supplies the platform, quoted disabled-tool list, executable path and pins. The installer writes Linux then macOS digests into the dynamic receipt. Linux x64 and macOS arm64 are the supported platforms. A system SHA-256 tool reports the digest and `cmp` compares the exact prefixed value including the newline. The executable path must stay stable during this check. Temporary executables use a private directory. The shell propagates failures from system commands, mise, `prepare-template` and the retention script.

The workflow runs `sh .chrono-harness/check-template-host.sh "$GITHUB_REPOSITORY" "$HOST_BRANCH" "$CHRONO_PR"` from the checkout root. The event supplies the repository and default branch. The pinned PR client Action supplies its verified executable. It reads the symbolic link target with `readlink -n` while preserving trailing newlines. `mise ls --current --json http:chrono-pr` includes requested but missing versions and returns an empty array for an unselected or disabled tool. jq compares the repository and branch using compact JSON. A link or binding mismatch exits 1, success exits 0, and other failures keep the relevant command's diagnostics and exit status. Generated repositories consume the distributed scripts. The upstream template runs the Verus proof and generation comparisons.


## Browser decisions

The web test plan runs `verify.browser-policy`. Verus checks `browser_policy.rs` with both strict flags and compiles it. The executable emits one result for every combination of the Boolean facts for each decision. The JavaScript driver imports the same `web/src/browserPolicy.ts` functions as the portal and checks each result, rejected outcomes included. It requires every exported decision and every input combination exactly once.

The router supplies recognized locales, page membership and URL normalization. The assistant supplies the current host, personal grant and session subject. The permission editor supplies session state, draft validity, edits and save state. Browser APIs, identity observations, React effects, rendering and asynchronous delivery are integration boundaries. The web tests exercise concrete URLs, account tool calls and server response shapes.

Lean4Human also checks the headings and links shown for proofs and disproofs, reference existence and tag annotations. The API supplies the statement status and references. For example, the details page hides contribution evidence when an unproved record still contains a contribution.

The appearance decision accepts a deployment only with its registered layout and theme, a normalized name, a Boolean or absent assistant flag, and a valid optional service description. The API uses the Verus-checked functions in `api/src/config_policy.rs` after Serde parses the site-specific enums and environment values. The server trims the name, enables the assistant by default, and selects direct or complete catalog service settings. JSON, Unicode, regular expression and environment parsing are inputs to these contracts. The formula picker matches the problem, target, baseline and digest against the problem detail before presenting LaTeX.
