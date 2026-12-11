# Deploy your app

**English** · [简体中文](deployment.zh.md)

The manual steps below apply to a separately managed instance. For Lean4Human production, follow [Deploy on merge](#deploy-on-merge). [Quickstart](quickstart.md)

## Publish the web and API images

In your repository, open **Actions → Publish Nyx app → Run workflow** and select the branch. Fill in `project` and `app`. Leave `org_id` blank for a personal app. For an organization app, enter its NyxID organization UUID and use a NyxID account with the organization admin role. From the selected revision, enter the full SHA from `git rev-parse HEAD` as `candidate`. For `base`, use the merge base of that commit and the default branch (`git merge-base HEAD origin/BRANCH`, replacing BRANCH with your default branch). If the result equals HEAD, use the first parent (`git rev-parse HEAD^1`). For the first commit, leave `base` empty and select `initial`.

Open the successful run’s **Summary**. Run its first command block to sign in with the NyxID CLI and download that run’s `app.json` and `images.patch.json` with `gh`. You can also get both files from the run’s **Artifacts**. If the GHCR packages are private, give chrono-cd pull access to both images before creating the app. [CLI setup and private packages](../infra/chrono-cd/README.md#first-deployment)

## Create or update the deployment

- **First deployment.** Run the Summary’s create command (**首次创建**). It sends the full `app.json` with `PUT` and `If-Match:0`. The manifest requests managed MongoDB. chrono-cd creates the project with its first app.
- **Existing app.** Run **Publish Nyx app** with the same `project`, `app` and `org_id`. In the new run’s Summary, use the image update command. Its `PATCH` updates both images and preserves the capacity settings of each service. [Updates and rollback](../infra/chrono-cd/README.md#updates-and-recovery)

## Verify the running app

If this checkout has a local resource inventory, find `lean4human/local-resources.md` in the directory returned by `git rev-parse --path-format=absolute --git-common-dir`.

Open the `url` from the create or update response. Run the Summary’s status command and check for `phase: ready`, ready replica counts for both services that meet their fixed or autoscaling targets, and `route.serving: true`. Compare the running image digests in `pods[].app_container.image_id` with `images.patch.json`. Open `/api/app` on the same origin and check the published `name`, `layout` and `theme`.

## Deploy on merge

Both environments use the project and app `apps/lean4human`. The `main` branch uses `CD_ORG` for production. The `dev` branch uses `STAGING_CD_ORG` for staging. Restrict each GitHub environment to its branch and store its own scoped `CHRONO_CD_API_KEY` there. Each app starts with two web replicas, three API replicas and its own MongoDB database. For CPU autoscaling in staging and production, the web minimum is two and the API minimum is three. Each service uses the maximum replica count granted to the organization by the platform. [Production](https://lean4human.org) · [Staging](https://lean4human-lean4human-staging.apps.nyxid.ai)

### From requirements to staging

1. Open an issue in the responsible repository with the affected user, current behavior, requirement and observable acceptance criteria. Use a parent roadmap and GitHub sub-issues for work spanning components or dependent deliveries. Record component ownership, state and interfaces, recovery and delivery order in the roadmap. Fix a confirmed upstream defect in the owning repository and track adoption here.
2. Treat changes to concurrency, persistent state, external failure recovery, the cost of a critical operation or deployment gates as complex. Before merging into dev, run local stress, fault-recovery and performance tests against the affected production entry point. Set the data size, concurrency, failure point, recovery assertion, measurement window and threshold in advance. Register reproducible scenarios in the relevant required check. Record the candidate revision, commands, measurements and exit status in the PR. CI repeats the checks in its own environment.
3. For example, a promotion change can exercise the real selector against controlled GitHub responses, checking concurrent selections, the outcome of a failed page read and P95 selection latency. For a database change, run the affected query against a local database populated with representative records. Document the metric and its threshold in the issue.

### Promote from staging to production

1. Open the **Publish Nyx app** run for the merged dev revision. The deploy job verifies the serving route, two web replicas, the API target for the current capacity policy and the running image digests. It then opens the HTTPS origin returned by the rollout and reads the home page, `/api/app` and the public thread list. A job that completes these checks uploads `staging-verified`.
2. Merge the verified dev revision into main by PR. The production workflow reads the verification artifact from a successful staging deployment on dev in this repository and checks the source commit, tree, run and attempt. Identical trees qualify. A staged ancestor also qualifies if the registered FILEMAP comparison of the two revisions reports no changes to web, API or deployment inputs. Production deploys the same two GHCR digests using its own organization and the current generation, then verifies the running production replicas and images. Close each sub-issue and the roadmap when its acceptance criteria have been verified.
3. For a pending rollout, retain the original run, generation and manifest. Once the platform reports completion, follow the [read-only verification instructions](../infra/chrono-cd/README.md) for that generation. The promotion artifact expires after seven days. Within GitHub’s rerun window, rerun all jobs on the corresponding dev push to renew verification, then rerun the main promotion. If the old run is beyond that window, use **Publish Nyx app → Run workflow** on dev with the configured staging project, app and organization, candidate and base. Once verified, select main and the configured production destination to run the same promotion check. For a production rollback, stage and verify the desired version before promoting it.

### Release a single PR as a hotfix

1. When dev contains changes that are still under review for production, create a `hotfix/<name>` branch from current main and bring over the reviewed fix and its required dependencies. Check the entire diff against the live version and open a PR into main. The required `check` tests the proposed merge against dev as described below. Merge after the checks pass. The main push attempts ordinary promotion. If it lacks a matching staging receipt, the release owner can dispatch a hotfix.
2. Verify that dev already includes the main changes. If any are missing, bring them back to dev by PR. The workflow uses the common ancestor of the main candidate’s first parent and dev as the base of a trial merge. The merge must succeed and produce exactly the dev tree. This allows additional features on dev and fixes cherry-picked onto both branches.
3. In **Publish Nyx app → Run workflow**, select `main`, enter its full `candidate` SHA, the `base` described above, and the production project, app and `CD_ORG`. Select `hotfix`. The workflow builds and tests the web and API images from that SHA and verifies their GHCR digests. Under the production deployment lock it reads main and dev again before deploying those digests and verifying the running replicas. The summary records the revisions used for both checks.
4. If dev lacks the fix or the trial merge conflicts, reconcile and verify dev, then retry the same main candidate. If main advances, review the new candidate’s full release scope before dispatching again.

## Switch the catalog to indexed reads

Deploy the compatible writers to the target environment and verify the image of every API replica before deploying the direct readers. The first direct reader reconciles existing ready problems against their verified receipts, then records completion in `catalogSnapshots`. Later replicas fill missing public versions. The first catalog request can wait for preparation. Verify the `catalog_public_evidence_ready` event on each running replica and request the Chinese problem list.

After repairing a historical receipt directly, run `chrono-app-api rebuild-public-evidence PROBLEM_ID` with the same database settings and check the public list and detail. Run `chrono-app-api rebuild-public-evidence` to reconcile the full catalog after restoring a backup, running older writers, or changing evidence for an unknown set of problems. The single-problem command exits unsuccessfully if the ready problem does not exist. Roll direct readers back to the compatible writer image first. [Migration and acceptance](https://github.com/the-omega-institute/lean4human/issues/669)

## Locate a request in chrono-cd logs

The gateway sends `/api` to the summer-rs service and browser pages to Nginx. Each origin request emits a JSON `http_request` event to stdout. Publicly cacheable API responses and hashed assets omit the origin request ID. Other responses carry it in `x-request-id`. chrono-cd reads current container output and serves historical events from VictoriaLogs. Use the service name and request ID together.

| Service | Log fields after JSON decoding | Route and duration |
| --- | --- | --- |
| API | `fields.event`, `fields.request_id`, `fields.method`, `fields.route`, `fields.status`, `fields.duration_ms` | Route template and elapsed milliseconds |
| Web | `event`, `request_id`, `method`, `route`, `status`, `duration_s` | Route category and elapsed seconds |

Sign in with NyxID. Set `CD_PROJECT`, `CD_APP` and, for an organization deployment, `CD_ORG` to the values used for the release. Set `APP_URL` to the verified site origin. Read the service names from the deployment status.

```sh
base="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
scope=${CD_ORG:+org_id=$CD_ORG}
nyxid proxy request chrono-cd "$base/status?${scope}" --output json |
  jq '{phase, services: (.services | keys)}'
```

Set `service` to the API service name. Send a GET request, record its response ID, then look for that event in the current pods. The web health probe stays silent. Successful API probes log at DEBUG.

```sh
request_id=$(curl -fsS -D - -o /dev/null "$APP_URL/api/openapi.json" |
  awk 'tolower($1) == "x-request-id:" {gsub(/\r/, "", $2); print $2}')
printf '%s\n' "$request_id"
nyxid proxy request chrono-cd "$base/logs?service=$service&tail=200&$scope" --output json |
  jq --arg id "$request_id" '.pods[].logs | split("\n")[] | fromjson? |
    (.fields // .) | select(.event == "http_request" and .request_id == $id)'
```

For historical data, chrono-cd stores each JSON line in `_msg`. The query below decodes it and projects only the timestamp and matching request details.

```sh
prefix=fields.
query=$(jq -nr --arg p "$prefix" --arg id "$request_id" '
  "* | unpack_json | filter \($p)event:=\"http_request\" AND \($p)request_id:=\($id | tojson) | fields _time, \($p)request_id, \($p)method, \($p)route, \($p)status" | @uri')
nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&query=$query&limit=10&$scope" --output json |
  jq '{start,end,count,truncated,lines}'
```

To trace a web request, open a page and copy its `x-request-id` from the response headers. Set `request_id` to that value, `service` to the web service and `prefix=''` before building the query. Confirm the response status and route category. A page and an API call from it each have their own request ID.

History covers 90 days. Each query defaults to the last hour and accepts RFC 3339 UTC `start` and `end` up to 31 days apart. The maximum result is 10,000 rows. If `truncated` is true, narrow the time window. The `errors` and `warnings` presets search by keyword. Use the structured status field to identify an HTTP failure.

For a restarted container, pick a pod whose `app_restarts` is positive, set `pod` to its name and read its previous instance. For a replaced pod, use the historical query with the incident window.

```sh
nyxid proxy request chrono-cd "$base/status?$scope" --output json |
  jq --arg s "$service" '.services[$s].pods[] | select(.app_restarts > 0) | .name'
nyxid proxy request chrono-cd "$base/logs?service=$service&pod=$pod&previous=true&tail=200&$scope" --output json
```

## Compare durations over a fixed window

Reuse `base` and `scope` above. Set `start` and `end` to RFC 3339 UTC timestamps, for example `2026-12-08T17:00:00Z` and `2026-12-08T19:00:00Z`. Set `web_service` and `api_service` to the service names from deployment status. Each query aggregates operations completed within that window across all replicas of one service.

```sh
summary() {
  service=$1 event_field=$2 event_name=$3 groups=$4 duration=$5
  query=$(jq -nr --arg e "$event_field" --arg n "$event_name" --arg g "$groups" --arg d "$duration" '
    "* | unpack_json | filter \($e):=\($n | tojson) | stats by (\($g)) count() as samples, sum(\($d)) as total, avg(\($d)) as mean, quantile(0.95, \($d)) as p95, max(\($d)) as maximum | sort by (total desc)" | @uri')
  nyxid proxy request chrono-cd "$base/telemetry/logs?service=$service&start=$start&end=$end&query=$query&limit=1000&$scope" --output json |
    jq -e 'if .lines == null then error(.message // "missing lines") else {start,end,truncated,groups:.count,lines} end'
}
summary "$web_service" event http_request 'method,route,status' duration_s
summary "$api_service" fields.event http_request 'fields.method,fields.route,fields.status' fields.duration_ms
summary "$api_service" fields.event operation_timing 'fields.operation,fields.outcome' fields.duration_ms
```

Each row gives its completion count (`samples`), cumulative duration (`total`), mean, P95 and maximum. Rows are sorted by cumulative duration. Nginx measures seconds from the first request bytes to request completion. The API measures milliseconds from middleware entry until the handler returns a response. Internal operations also report milliseconds, including fractions. The gateway routes web and API requests separately.

| Internal operation | One sample covers |
| --- | --- |
| `dispatch.owner_lookup` | One MongoDB lookup of the dispatch host, including a reread after contention |
| `dispatch.local`, `dispatch.remote` | One dispatch call through the local or remote actor, including connection setup and the reply for remote calls |
| `github_*_headers` | A GitHub client call during provisioning or verification, from send until response headers or transport failure. Body reads follow this boundary. |
| `snapshot_contributors`, `snapshot_taxonomy`, `snapshot_hot_problems` | One attempted snapshot load, grouped by outcome. Skipped refreshes produce no load sample. |
| `honors_projection_leaderboard`, `honors_projection_author` | A materialized read attempt. Divide `hit` by `hit + fallback` for each operation. |
| `contributor_profile_cache` | A public or private author-index lookup. Divide `hit` by `hit + miss` and report `error` separately. |

Compare equal windows, the same groups and similar traffic before and after an optimization. Read P95 alongside sample count, especially for low-volume groups where one request can determine the percentile. HTTP duration already includes synchronous dispatch waits. Concurrent operations can overlap, and a window spanning a rollout may include multiple versions. The response's `groups` counts returned rows. If `truncated` is true, add a route or operation filter and repeat the query. A window without completed samples has no meaningful percentile.

## Cloudflare caching for anonymous API reads

After deploying the origin policy, set **Bypass cache** for the `/api/` prefix on `lean4human.org`. Add an **Eligible for cache** rule after it using the expression below. Cloudflare applies the last matching cache setting. Identity headers, WebSocket upgrades and truncated header lists keep the request on the bypass path. The hot list also takes that path to return votes for the current account. [Cache Rules settings](https://developers.cloudflare.com/cache/how-to/cache-rules/settings/)

```text
(http.host eq "lean4human.org"
 and http.request.method in {"GET" "HEAD"}
 and not http.request.headers.truncated
 and not has_key(http.request.headers, "cookie")
 and not has_key(http.request.headers, "authorization")
 and not has_key(http.request.headers, "x-chrono-expected-subject")
 and not has_key(http.request.headers, "x-nyxid-identity-token")
 and not has_key(http.request.headers, "x-nyxid-delegation-token")
 and not has_key(http.request.headers, "upgrade")
 and (http.request.uri.path in {
   "/api/app" "/api/v1/leaderboard" "/api/v1/problems"
   "/api/v1/problems/overview" "/api/v1/problems/tags" "/api/v1/problems/subjects"
 } or (starts_with(http.request.uri.path, "/api/v1/problems/L4H-")
       and not (http.request.uri.path wildcard "/api/v1/problems/*/*"))))
```

Set edge TTL to **Use cache-control header if present, bypass cache if not** and browser TTL to **Respect origin**. Use the default host, path and full query string in the cache key. Keep Query String Sort off to preserve locales, repeated filters and pagination cursors. Place both rules after any applicable general rules and check for later overrides. The origin gives shared responses a one-second lifetime. Identity requests and failed responses carry `no-store`. Hashed web assets use static asset caching.

Send two GETs for the same public URL at the same edge location within one second. Check for `CF-Cache-Status: HIT` on the second response and compare the status and body. Read the same URL anonymously and with a session, then repeat in reverse order. The session request must reach the origin and return `no-store`. To roll back, keep the API bypass rule, disable the eligibility rule and purge existing API entries. [Requirements and acceptance evidence](https://github.com/the-omega-institute/lean4human/issues/853)
