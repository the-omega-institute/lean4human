# Deploy your app

**English** · [简体中文](deployment.zh.md)

Use the repository you created from the template. Commit your defaults to the branch you intend to publish. [Quickstart](quickstart.md)

## Publish the web and API images

In your repository, open **Actions → Publish Nyx app → Run workflow** and select the branch. Fill in `project` and `app`. Leave `org_id` blank for a personal app. For an organization app, enter its NyxID organization UUID and use a NyxID account with the organization admin role. From the selected revision, enter the full SHA from `git rev-parse HEAD` as `candidate`. For `base`, use the merge base of that commit and the default branch (`git merge-base HEAD origin/BRANCH`, replacing BRANCH with your default branch). If the result equals HEAD, use the first parent (`git rev-parse HEAD^1`). For the first commit, leave `base` empty and select `initial`.

Open the successful run’s **Summary**. Run its first command block to sign in with the NyxID CLI and download that run’s `app.json` and `images.patch.json` with `gh`. You can also get both files from the run’s **Artifacts**. If the GHCR packages are private, give chrono-cd pull access to both images before creating the app. [CLI setup and private packages](../infra/chrono-cd/README.md#first-deployment)

## Create or update the deployment

- **First deployment.** Run the Summary’s create command (**首次创建**). It sends the full `app.json` with `PUT` and `If-Match:0`. The manifest requests managed MongoDB. chrono-cd creates the project with its first app.
- **Existing app.** Run **Publish Nyx app** with the same `project`, `app` and `org_id`. In the new run’s Summary, use the image and replica update command. It sends `images.patch.json` with `PATCH` to set the two service images and request two web replicas and three API replicas. [Updates and rollback](../infra/chrono-cd/README.md#updates-and-recovery)

## Verify the running app

If this checkout has a local resource inventory, find `lean4human/local-resources.md` in the directory returned by `git rev-parse --path-format=absolute --git-common-dir`.

Open the `url` from the create or update response. Run the Summary’s status command and check for `phase: ready`, two ready web replicas and three ready API replicas and `route.serving: true`. Compare the running image digests in `pods[].app_container.image_id` with `images.patch.json`. Open `/api/app` on the same origin and check the published `name`, `layout` and `theme`.

## Deploy on merge

After the first deployment, configure `CD_PROJECT`, `CD_APP` and, for an organization app, `CD_ORG` to match the existing destination. Set `CHRONO_CD_API_KEY` in the GitHub `production` environment. When release inputs change on the default branch, Actions publishes and verifies both images. Open **Deployments → production → View deployment** or find the verified URL, generation and revision in the run’s **Summary**. [Branch rules and scoped credential setup](../infra/chrono-cd/README.md#enable-continuous-deployment)

## Locate a request in chrono-cd logs

The gateway sends `/api` to the summer-rs service and browser pages to Nginx. Each service returns an `x-request-id` response header and emits a JSON `http_request` event to stdout. chrono-cd reads current container output and serves historical events from VictoriaLogs. Use the service name and request ID together.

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
request_id=$(curl -fsS -D - -o /dev/null "$APP_URL/api/app" |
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

Compare equal windows, the same groups and similar traffic before and after an optimization. Read P95 alongside sample count, especially for low-volume groups where one request can determine the percentile. HTTP duration already includes synchronous dispatch waits. Concurrent operations can overlap, and a window spanning a rollout may include multiple versions. The response's `groups` counts returned rows. If `truncated` is true, add a route or operation filter and repeat the query. A window without completed samples has no meaningful percentile.
