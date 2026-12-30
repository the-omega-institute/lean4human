# Quickstart

**English** · [简体中文](quickstart.zh.md)

## Run Lean4Human

1. Clone Lean4Human or your fork.
2. Follow the local setup guide to install prerequisites and start Docker. From the repository root, run the registered development task. [Local setup and database options](../README.md#run-lean4human-locally)

   ```sh
   mise trust
   mise run app-dev
   ```

3. Open <http://localhost:5173/en/>. On the same origin, <http://localhost:5173/api/app> should return JSON with the values from `app.config.json`. The defaults for `name`, `layout` and `theme` are `Lean4Human`, `workspace` and `nyx`.

## Set the site palette

Edit `app.config.json` and restart the API. Reload the catalog and check the deployed values at `/api/app`.

## Verify and stop the local app

Run `mise run app-dev check` from the repository root. Each of two local accounts should start authorization on replica A, complete the callback on B and read its session on C. Signing out of one account should leave the other account active. For concurrent configuration reads, expect both `requests` and `success` to be 120 and `p95_ms` below 1000. Check the HTTP and WebSocket results before, during and after the outage of replica B.

Run `mise run app-dev down` to stop this project's containers. Data and keys remain available for the next start. These steps need no deployment access.

Before connecting the Assistant, check the [current SDK and tool permissions](identity.md). For persistence changes, see the [event library and recovery example](architecture.md). To ship a change, follow the [deployment guide](deployment.md#deploy-on-merge) to verify the integration branch, open a PR to `dev` and check the configuration on staging after merge.

## Develop with AI agents

Run `mise run harness-setup` from the repository root to bind the tools. For additional development guides, choose the optional OpenChrono plugin for your agent in the [upstream guide](https://github.com/ChronoAIProject/chrono-app-template/blob/ff8e36b553d778c9b453ae45900893afcb10f306/docs/quickstart.md#develop-with-ai-agents). Only workflows that call `openchrono` need the [separate CLI](https://github.com/ChronoAIProject/OpenChrono/blob/06d2d91a342a1421549fe01bf308ee3a5a49ea5a/README.md#install-the-plugin-and-released-cli). Check it with `mise exec -- openchrono --version`. The plugin leaves the [registered CI checks](../.chrono-harness/projects.json) unchanged. Follow the [repository guide](../CLAUDE.en.md) and [application frameworks skill](../.agents/skills/app-frameworks/SKILL.md).
