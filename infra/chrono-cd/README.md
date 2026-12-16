# Deploy to chrono-cd

**English** · [简体中文](README.zh.md)

GitHub Actions builds and pushes separate Linux amd64 web and API images from your repository. You can create the first deployment locally using your NyxID account. Configure a production environment to deploy later changes on merge. The API image includes the repository's `app.config.json`.

## First deployment

1. Open **Actions → Publish Nyx app → Run workflow** in your repository and choose the branch. Supply `project` and `app`. For a personal app leave `org_id` empty. For an organization app supply its NyxID UUID and sign in as an organization admin. The first app creates its project. From the selected revision, enter the full SHA from `git rev-parse HEAD` as `candidate`. For `base`, use the merge base of that commit and the default branch (`git merge-base HEAD origin/BRANCH`, replacing BRANCH with your default branch). If the result equals HEAD, use the first parent (`git rev-parse HEAD^1`). For the first commit, leave `base` empty and select `initial`.
2. Open the successful run's **Summary**. Use the first command block to sign in to NyxID and download this run's `app.json` and `images.patch.json` with the GitHub CLI. You can also download **Artifacts** from the run and unzip them into the directory named in the Summary. Artifacts expire after seven days. [Install the NyxID CLI](https://github.com/ChronoAIProject/NyxID/blob/main/skills/INSTALL.md) · [GitHub CLI](https://cli.github.com/)
3. For private GHCR packages run `nyxid connect github --scope read:packages` and connect a GitHub account with read access to both images. Public packages need no pull credential. The connected credential path requires GitHub credential forwarding on the platform. You can also supply `registry_credential` in a private local copy of the creation request.
4. Run the **create** command in the Summary. It submits the full spec with `PUT` and `If-Match:0`. A `409 stale_generation` means you should check the destination. If upgrading your own existing app, run the **update images** command.
5. Open the response's `url`. Use the Summary's status command to check `/status` for `phase: ready`, two ready web replicas and three ready API replicas running the published digests and `route.serving: true`. Read `/api/app` at the same origin to check the deployed name, layout and palette.

Project and app names accept 1–40 lowercase letters, digits and internal hyphens. App names must be unique within a personal or organization scope. The platform reserves some names. Run `nyxid proxy request chrono-cd api/v1/account --output json` to inspect permissions, quota and organization IDs.

## Proxy identity event storage

Proxy authentication defaults to MongoDB. Set `EVENT_STORE_PROVIDER=redis` and supply the `REDIS_URL` service secret to use per-assertion keys on a durable Redis server. A production hotfix can update one verified legacy API image to another directly. The API Dockerfile declares the replay format implemented by the image. Verify a format change in staging before promotion. The publisher rejects unknown formats before writing to the cluster. The first upgrade from a managed legacy image deploys a verified dual-claim image. For an autoscaled API, the publisher preserves the autoscaler and checks its live replica target. The publisher verifies that every legacy API pod has exited and allows 66 seconds before installing the keyed release. When the job applies both generations, it allows eight minutes for the bridge and four for the final rollout, leaving time for requests and verification within the 15-minute job. A pending bridge stops the release at that generation. [Configuration, upgrade and rollback](../../api/README.md#assertion-recovery)

## MongoDB

The creation manifest requests the managed `mongodb` add-on. chrono-cd provisions a database and a database-scoped user for the app, then injects the connection URI and database name into the API container as `MONGODB_URI` and `MONGODB_DATABASE`. These values do not need to be copied into GitHub. The web container communicates with the API over HTTP.

New manifests set `MONGODB_MAX_POOL_SIZE=8` on the API service. Each API process has one pool per MongoDB server. Set a positive 32-bit integer in the API service environment to tune an existing app. Image updates preserve the live setting. The default is 8. An empty, zero, non-integer or overflowing value fails API initialization. Size the pool against the database topology, connected processes during rollout and other clients. Restore the previous value to roll back and check the ready replica count. [Connection budget and tenant capabilities](../../docs/architecture.md#mongo-pool-budget)

For an existing installation created before MongoDB was enabled, set `CD_APP_PATH` to the app request path in your release Summary, including any organization query. Set `API_SERVICE` to the name of its service with route `/api`. In Bash, use your logged-in NyxID owner account to add the binding once:

```bash
(
  set -euo pipefail
  generation=$(nyxid proxy request chrono-cd "$CD_APP_PATH" --output json | jq -er '.generation')
  jq -n --arg api "$API_SERVICE" '{
    addons: {mongodb: {}},
    services: {($api): {addon_env: {mongodb: {uri: "MONGODB_URI", database: "MONGODB_DATABASE"}}}}
  }' | nyxid proxy request chrono-cd "$CD_APP_PATH" --method PATCH \
    --header "If-Match:$generation" --data - --output json |
    jq -e '.addons.mongodb | {database, provisioned_at}'
)
```

Refresh any existing deployment key's scope from the updated spec, then publish the API. Ordinary image updates retain the add-on and its data. The app view reports `addons.mongodb.database` and `provisioned_at`. The built-in rotation endpoint changes the database credential and rolls services using it. Deleting an app releases its scoped database user. The explicit deletion option `purge=true` also drops that app's data. If first creation returns a capacity-related `409 conflict`, check the platform's add-on capacity with its operator. [Deployment key scopes](credentials.md)

For local development, `mise run app-dev` installs MongoDB 7.0.34 and runs it on `127.0.0.1:27018` alongside the API and web processes. Local data persists in the ignored `.local/mongodb/` directory after Ctrl+C. To use an existing development database, export both `MONGODB_URI` and `MONGODB_DATABASE` before running the same command.

## Enable continuous deployment

Complete the first deployment, then configure these settings in your generated repository.

| GitHub setting | Value |
| --- | --- |
| Settings → Rules → Rulesets | Target the default branch. Require pull requests and the GitHub Actions status check `check`. Run one PR to make the check available in the picker. |
| Settings → Environments → production | Restrict deployment branches to `main` (use `dev` for staging). Add `CHRONO_CD_API_KEY` as an environment secret. [Create and scope the key](credentials.md) |
| Settings → Secrets and variables → Actions → Variables | Add repository variables `CD_PROJECT` and `CD_APP`. Set `STAGING_CD_ORG` and `CD_ORG` to the respective staging and production organization IDs. |

Every PR gets a `check` covering affected components and harness setup. Dev builds images and deploys them to staging. A `release/current` PR into main promotes the staged images for a batch. A `hotfix/*` PR based on main ships one item using its staging evidence and the single-item candidate’s image tests. The deploy job takes the environment lock and updates against the current generation. **Deployments → production → View deployment** opens the verified site. [Promotion and recovery](../../docs/deployment.md#deploy-on-merge)

Both environments use the project and app `apps/lean4human`. The `main` branch uses `CD_ORG` for production. The `dev` branch uses `STAGING_CD_ORG` for staging. Restrict each GitHub environment to its branch and store its own scoped `CHRONO_CD_API_KEY` there. Each app starts with two web replicas, three API replicas and its own MongoDB database. For CPU autoscaling in staging and production, the web minimum is two and the API minimum is three. Each service uses the maximum replica count granted to the organization by the platform. [Production](https://lean4human.org) · [Staging](https://lean4human-lean4human-staging.apps.nyxid.ai)

### Optional stats worker

Provision `<service-prefix>-stats` once in each intended environment using the [worker settings](../../api/README.md#optional-participation-and-catalog-metrics). Use an API digest containing the command. Refresh the exact deployment scope after provisioning. GitHub Actions builds two images. The automatic deploy step uses the API digest for both roles in a single generation, then verifies both workloads. No scheduled workflow is needed. The worker must keep the default entrypoint, `args: ["stats-worker"]`, one fixed replica, `expose: "none"`, no routes and OTLP without traces. Its absence does not enable it. The manual two-image patch does not update a worker. Before reverting to a version without the command, remove the worker and refresh the scope.

## Updates and recovery

For a separately managed instance, choose the same project, app and organization in **Publish Nyx app**. After changing either service’s capacity policy and before the next automatic release, refresh the deployment key’s exact scope from the live spec. For fixed capacity it pins two web or three API replicas. For an autoscaled service it pins the configured scaling policy and resources. Check that the organization has enough pod, CPU and memory quota for the rollout. [Refresh an existing key](credentials.md)

Download the new artifacts and run the update command. Its `PATCH` updates both images and preserves each service’s current capacity settings. For an organization deployment it sets the API’s `NYXID_ORG_ID` to the selected owner. Other environment, resource and service settings are preserved. To roll back, use the earlier digests in a patch generated by the current release script. Older artifacts may clear autoscaling. For an older API that requires a single instance, scale the API down to one, confirm its status, then restore the image.

After an automatic apply, the deployment job allows eight minutes for startup and reads status once. During a rolling update, promotion can proceed while an extra pod exits if the same generation is serving, the updated and ready counts meet each service’s target (two web and three API replicas in fixed mode, or the desired count from that service’s autoscaler), and every ready pod runs its service's requested image. If that generation is still `progressing`, the script exits with code 75. Keep the run’s `app.json` and the accepted generation from its log. After the platform confirms completion, use the original checkout, destination and credentials to run `CD_VERIFY_GENERATION=130 cargo +1.97.0 run --quiet --locked --manifest-path infra/chrono-cd/Cargo.toml -- deploy app.json`, replacing 130 with that generation. This reads the deployment and rejects a superseded generation or a different image.

After a timeout or apply error, inspect the app and `/status` using the paths in the Summary. The app view's `spec.services` gives the intended images. `pods[].app_container.image_id` identifies the running images. Compare them with the two digests from the run before deciding whether another update is needed.

## Services

| Service | Replicas at creation | Public route | Container port | Probe |
| --- | --- | --- | --- | --- |
| web | 2 | `/` | 8080 | `/healthz` |
| api | 3 | `/api` | 8080 | `/api/healthz` |

chrono-cd uses longest-prefix routing on the app origin. Both containers run as numeric non-root users. The build tags record the Git commit. Deployment uses the exact `@sha256:…` references returned by the push. Service names are normally `<app>-web` and `<app>-api`. Long app names and reserved service prefixes produce short derived names. Use the actual keys in the artifact.

### Troubleshoot GitHub App failures

In the API service's stored logs, filter by `fields.event:"problem_provisioning_failed"` and the problem ID to find the failed step. Use the same `fields.github_request_id` to find `github_response_failed`. That event records the GitHub operation, HTTP status, available rate-limit and permission fields, and a recognized error reason. The rate-limit reset uses Unix seconds. Network errors use `github_request_failed`.

Unexpected HTTP status bodies are limited to 8 KiB and 250 milliseconds. Topic provisioning REST JSON responses are limited to 16 MiB. GraphQL bodies use the request deadline, with an 8 KiB cap for mutations and a 4 MiB cap for proof queries. The logs record recognized reasons and omit raw bodies, credentials, and URL query strings. When GitHub returns GraphQL errors with HTTP 200, the event records the actual HTTP status and the GraphQL operation.

If a parallel request ends early after receiving an unexpected response, `body_cancelled` preserves its response headers. Initial commit reads that return a retryable 409 are recorded immediately as `initial_commit_pending`. Find account linking failures by the `exchangeUserToken` or `readAuthorizedUser` operation.

### Verified deployment decisions

The native deployment and credential-scope commands call the Rust policy functions directly. The registered check proves their contracts with strict Verus and uses Rust behavior tests for I/O and recovery.

The contracts cover the target app, project and owner, accepted positive generation, explicit missing-app response, whether a write is necessary for the web and API image observations, the next generation and final readback. Rollout acceptance checks the route, desired replica count, counts of ready and updated replicas, and digest observations for all ready pods. The scope command uses the same identity predicate and checks for one bound service and one uniquely identified matching operation. The Rust adapter supplies the decoded HTTP fields, image-string comparisons, service enumeration and request bodies. Fixtures exercise those adapters. Registry provenance, the deployment provider, the Kubernetes observations, Rust code generation and the operating system are external assumptions.
