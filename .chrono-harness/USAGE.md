# Engineering tools for template maintainers

**English** · [简体中文](USAGE.zh.md)

In the repository root, run `mise trust` and `mise run harness-setup`. The installer uses the exact releases in `tool_versions` and selects the most recent stable releases for the remaining tools. It verifies the SHA-256 for the current platform. This channel applies to branches and detached commits. Rust and Verus use the compatible versions in the template. Successful selections and Linux/macOS checksums are stored in `.chrono-harness/state/tool-selection/versions.toml`. The generated mise configuration resolves download URLs. A GitHub pagination error stops installation and preserves the previous successful selection.

## Update the upstream template

The application upstream for Lean4Human is the dev branch of Chrono App Template. Copier manages the tool choices in `template-answers.yml`. This repository maintains its own [application file registry](FILEMAP.json). [Upstream template](https://github.com/ChronoAIProject/chrono-app-template)

For a template update, start an integration branch from the latest application `dev` and run the following in that branch. Review changes against the application’s repository binding, required `check`, translations and npm/Cargo dependency updates. Run the setup below and land the PR with a merge commit so the next update can reuse the shared Git history.

```sh
git fetch --no-tags https://github.com/ChronoAIProject/chrono-app-template.git dev
git merge --no-ff FETCH_HEAD
mise run harness-setup
```

## Save tool versions

After initial setup, update a clean checkout with Copier. This example selects preview releases for the repository, the latest stable `chrono-pr` and exactly `v0.1.0` of `chrono-diagnostics`.

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: \
  --answers-file .chrono-harness/template-answers.yml \
  -d tool_install_channels=preview \
  -d 'tool_versions={"chrono-pr":"stable","chrono-diagnostics":"v0.1.0"}'
mise run harness-setup
```

Commit the updated answers and generated files together so CI and fresh checkouts use those selections. Keys in `tool_versions` are executable names. Values can be `stable`, `preview` or an exact tag. The repository-wide `tool_install_channels` also accepts `pinned` to use the fixed recipe. [Pinned tool configuration](../.config/mise/conf.d/chrono-harness.toml)

Set `CHRONO_TOOL_CHANNEL=preview` for a single `mise run harness-setup` to temporarily select previews for all selected organization tools. The next normal run uses the saved channels. This override also accepts `stable` or an exact tag available for every selected tool. Inspect installed versions with `mise current`. To disable a tool, set e.g. `disable_tools = ["http:chrono-cache"]` in the mise `[settings]` and rerun setup.

Initial setup uses Git, mise and system commands. It reads the GitHub repository and default branch from origin and runs `prepare-template` with the verified `chrono-host-bootstrap`. With that tool disabled, setup temporarily installs a copy from the pinned recipe, verifies it and removes it after use.

## Work in this repository

The checkout adopts all upstream rules by default. Use `.chrono-harness/rules.json` to select rule IDs. The repository uses Simplified Chinese as its default working language. [Default working instructions](../CLAUDE.md) · [English edition](../CLAUDE.en.md) · [Application registry](FILEMAP.json)

Run `mise exec -- chrono-pr pr-reminders` to view local reminders. Use `mise exec -- chrono-pr pr-status --pr NUMBER --head-sha SHA` to query GitHub for a specific candidate. The origin supplies the repository. The platform event or remote HEAD determines the target branch. Configure required checks and timeouts in `.chrono-harness/pr-policy.json`.

Open a GitHub issue to use the included roadmap. Issue and milestone workflows follow the current repository default branch. A `version` entry in `.chrono-harness/release.json` groups issues by release.

## Retain local check artifacts

Repositories that store original check results in the runner can enable retention after the first setup and host configuration commit. Run the following command at the repository root, rerun `mise run harness-setup` and commit the generated policy.

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: --answers-file .chrono-harness/template-answers.yml -d local_check_retention=true
```

To expire the last successful full check report too, add `-d 'expire_local_check_slots=[".chrono-harness/state/collection/check.json"]'` to the same command and replace the example with the registered report path. The default list is empty. Move results requiring longer retention to durable storage before expiry.

<a id="rust-verus"></a>

## Rust business proofs

List handlers pass ordered rows and a page size to `api/src/pagination.rs`. The registered `verify.pagination` action proves that the function keeps the prefix of that size and returns its last index when the prefix is nonempty and more rows exist. A zero page size yields an empty page and no cursor. Threads and comments use a page size of 20 and read the ID at the returned index. The API behavior tests cover MongoDB ordering and HTTP responses. For new Rust decisions, write the business contract on the function used in production and register its source, Verus operation and test plan in FILEMAP and projects. Run `mise exec -- chrono-harness check` on the committed candidate.

Service account grants use the registered `verify.proxy-condition` operation and the production functions in `api/src/permissions/decision.rs`. The proof covers the personal administrator decision, candidate and revision requirements, and an update to one account list entry. It assumes the site has authenticated the NyxID signature, replay check and delegated responses, looked up the same action and subject in its policy, and applied a MongoDB revision check when persisting. The HTTP tests exercise those boundaries.

## Dependency updates

This template checks GitHub Actions, web npm packages (including Assistant SDK tags) and API Cargo dependencies daily against the current default branch. Enable **Allow auto-merge** and require the applicable PR checks for that branch to allow passing Dependabot PRs to merge automatically.

The app workflow skips harness installation checks by default. To verify installation on Linux x64 and macOS arm64, set the repository Actions variable `CHRONO_TEMPLATE_SETUP_CI` to `true`. The app’s aggregate check then requires both platforms to pass. Dependabot updates the pinned host-bootstrap, PR client and release verifier Actions separately.

Run `mise run harness-setup` once and commit the repository and branch settings before changing dependency updates. Copier's `dependabot_updates` accepts native v2 update entries with `package-ecosystem`, `directory` or `directories`, and `schedule`. For a weekly schedule, use `schedule.interval: weekly`. Put the full desired list under the top-level key `dependabot_updates` in a YAML data file, then apply it with the following command.

```sh
uvx --from copier==9.19.1 copier update --defaults --vcs-ref :current: --answers-file .chrono-harness/template-answers.yml --data-file updates.yml
```

Set `dependabot_auto_merge: false` for manual merges or `dependabot_updates: []` to disable scheduled updates. Review and commit `.github/dependabot.yml`, `.github/workflows/dependabot-auto-merge.yml` and the answers file together. GitHub's security updates are managed separately in repository settings.
