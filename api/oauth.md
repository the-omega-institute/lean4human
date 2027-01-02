# Sign visitors in with NyxID

**English** · [简体中文](oauth.zh.md)

**Account → Sign in with NyxID** uses OpenID Connect's authorization code flow. After sign-in the page shows the user identity NyxID confirmed. Each deployment registers its own OAuth client. Agents calling the API through NyxID use a separately registered connection. [API registration](README.md)

## Register an OAuth client

Set `APP_URL` to the HTTPS site origin returned by chrono-cd, without the trailing slash. For an organization app add `--org <your organization UUID>` to the registration command. Sign in to the NyxID CLI and use the same Bash session for the commands on this page so the variables and temporary directory stay available.

```bash
set +x
umask 077
oauth_dir=$(mktemp -d)
nyxid developer-app create --name 'My Nyx app' --client-type confidential \
  --redirect-uri "$APP_URL/api/auth/nyxid/callback" --allowed-scopes 'openid profile' \
  --delegation-scopes '' --broker-capability false --terminal --output json > "$oauth_dir/client.json"
```

`id` is the public client ID. Store the `client_secret` with the API. The official NyxID provider supports S256 PKCE, RS256 signatures and `client_secret_post`. For a self-hosted NyxID instance, set `NYXID_OAUTH_DISCOVERY_URL` on the API to its HTTPS discovery document.

## Configure chrono-cd

Set `CD_PROJECT`, `CD_APP` and `API_SERVICE` to your deployment values. The API service is the one with route `/api` in the create artifact. Set `CD_ORG` for an organization app. The following commands store two secrets, read the current generation and secret names, then merge the client's public configuration and declarations into the service spec.

```bash
(
  set -euo pipefail
  app_path="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
  scope=""
  if [[ -n "${CD_ORG:-}" ]]; then scope="?org_id=$CD_ORG"; fi
  openssl rand -base64 32 > "$oauth_dir/cookie-key"
  jq --rawfile key "$oauth_dir/cookie-key" \
    '{NYXID_OAUTH_CLIENT_SECRET:.client_secret,NYXID_OAUTH_ENCRYPTION_KEY:($key|rtrimstr("\n"))}' \
    "$oauth_dir/client.json" |
    nyxid proxy request chrono-cd "$app_path/services/$API_SERVICE/secrets$scope" \
      --method PUT --data - --output json
  nyxid proxy request chrono-cd "$app_path$scope" --output json > "$oauth_dir/app.json"
  jq --arg svc "$API_SERVICE" --arg origin "$APP_URL" --slurpfile client "$oauth_dir/client.json" \
    '{services:{($svc):{env:{PUBLIC_BASE_URL:$origin,NYXID_OAUTH_CLIENT_ID:$client[0].id},
      secret_keys:(((.spec.services[$svc].secret_keys // []) +
        ["NYXID_OAUTH_CLIENT_SECRET","NYXID_OAUTH_ENCRYPTION_KEY"]) | unique)}}}' "$oauth_dir/app.json" |
    nyxid proxy request chrono-cd "$app_path$scope" --method PATCH \
      --header "If-Match:$(jq -r .generation "$oauth_dir/app.json")" --data - --output json
)
```

Move the secrets you need to keep to your secrets manager, then remove the temporary files. Rotating the cookie key invalidates existing browser sessions. If CI/CD is enabled, refresh the deployment credential's scope against the new spec. [Deployment credential scope](../infra/chrono-cd/credentials.md)

Open `/en/account` and sign in. The page shows the verified account. For local development, register the exact callback on a test client and set `PUBLIC_BASE_URL=http://localhost:5173`.

## Browser session lifetime

If UserInfo is temporarily unavailable after a successful rotation, the API stores the new credentials encrypted and returns 503. The next request retries only UserInfo. Authentication stays suspended until verification succeeds. If the pending credentials expire or the exchange itself has an unknown outcome, sign in again. The API never replays the original refresh token.

Keep `openid profile` for this confidential client. In NyxID `8248bf96`, the [ordinary authorization code exchange and refresh](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L3053-L3111) both return a refresh token without requiring `offline_access`. The [broker branch](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L2892-L2929) checks that scope before returning a refresh token to the caller. The GitHub grant below has its own scope rules.

| Credential | Lifetime in the pinned NyxID source | How the API uses it |
| --- | --- | --- |
| [ID token](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/crypto/jwt.rs#L1258-L1286) | 3,600 seconds | Verify at sign-in and use its expiry to bound the first interval. |
| [Access token](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/config.rs#L1478-L1483) | `JWT_ACCESS_TTL_SECS` defaults to 900 seconds | Use the returned `expires_in`, capped at one hour per interval. |
| [Refresh token](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/services/token_service.rs#L1138-L1159) | `JWT_REFRESH_TTL_SECS` defaults to 604,800 seconds (seven days) from each issuance | A long idle period can require a new sign-in before day 30. Deployment settings can change both defaults. |

At callback the API encrypts the credentials in MongoDB's `discussionOAuthGrants`. The encrypted HttpOnly cookie carries the verified profile and, when saved, a random grant reference. OAuth tokens stay on the API. Only a nonempty refresh token and a confirmed insert enable a cookie with a fixed deadline of **30 days from sign-in**. Otherwise, the short login ends at ID token expiry or after one hour, whichever comes first. Any access grant for that short login also ends when its access token expires.

For a renewable session, the API checks the matching record and deadline before use. The first interval ends at the earliest of ID token expiry, access token expiry and one hour after sign-in. The next request needing the session triggers renewal. Idle time causes no requests.

```text
API replica -> MongoDB    claim this session's credential version once
            -> NyxID      POST /oauth/token with grant_type=refresh_token,
                          refresh_token, client_id and client_secret
            -> NyxID      GET /oauth/userinfo with the new Bearer access token
               | sub matches -> replace the claimed credentials in MongoDB
               |                -> same session, same 30-day deadline
               | missing or different sub -> deny access
```

NyxID returns no new ID token on refresh. Compare [UserInfo](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L3422-L3449) `sub` with the original verified subject. After a successful write, use the new grant until its access token expires, one hour elapses or the fixed deadline arrives, whichever comes first. An uncertain exchange must not be replayed. A missing record or unconfirmed renewal cannot authorize a request. MongoDB's TTL index cleans up expired records independently.

**Sign out** deletes this site's grant and clears its cookie. A late refresh cannot recreate the record. If deletion fails, retry after MongoDB recovers (HTTP 503). Upstream [`POST /oauth/revoke`](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L4096-L4134) can revoke the current refresh token for its client. The site detects this at the [next exchange](https://github.com/ChronoAIProject/NyxID/blob/8248bf96a143f1bab8115c1d4fba29bac0da9dee/backend/src/handlers/oauth.rs#L7757-L7770) (`invalid_grant`). A 200 response from revocation also covers unknown tokens and does not invalidate an ordinary access JWT immediately.

## Use organization discussions

Open **Discussions** and select one of your organizations. The API verifies the access token's subject at `/oauth/userinfo` and requests the current organization list or role from NyxID. If your short login lacks a usable grant, sign in again to use organization spaces. If NyxID cannot verify a role, operations that require it are unavailable. [Discussion permissions](README.md#discussion-spaces)

When you click **Add to my NyxID**, the site uses the [NyxID management client](src/auth/service_setup.rs) to read your personal connections. Existing connections open the setup or management page. If you have none, the site checks that the [catalog entry](README.md#let-people-add-the-deployment-to-their-own-nyxid) points to this deployment before requesting a hosted confirmation link. An incomplete inventory or unknown credential source stops setup.

Reading connections can provision services. Each action sends one inventory request, at most one catalog lookup and at most one link request. Each request has an eight-second deadline including the response body, with a 20 MiB limit on successful responses. If the link response is lost, the site does not resend the request automatically. Check your existing connections in NyxID first.

## Link an ORCID iD

Sign in and select ORCID on the account page. The [ORCID authorization code flow](https://info.orcid.org/documentation/integration-guide/getting-started-with-your-orcid-integration/) requests only `/authenticate`. Each account and iD can be linked once. The default reward is 100 Paper credits. Administrators can set a nonnegative integer in Paper settings. Zero allows linking with no bonus. Links cannot be reassigned and have no effect on author metadata.

Set `ORCID_CLIENT_ID` and `ORCID_CLIENT_SECRET` in the API service secret store. Register both exact callback URLs on the shared client.

- Production uses `https://lean4human.org/api/auth/orcid/callback`
- Staging uses `https://just-for-staging.lean4human.org/api/auth/orcid/callback`

The same-origin form sends the current subject to `POST /api/auth/orcid/start?locale=en`. The API derives the callback from PUBLIC_BASE_URL. MongoDB stores a single-use state digest in orcidOAuthStates for the initiating session, valid for ten minutes. The server exchanges the code and discards the token. The account page reads orcid and enabled from the private `GET /api/v1/account/orcid` response.

The orcidBindings document is the credit receipt. Both the Paper account key and canonical iD are unique. A new receipt stores the grant amount at binding. Later changes affect new bindings only. Receipts without a reward field count as 100 credits once. After an interruption, refresh the account page and authorize again only if the link is missing. Disabling the client preserves existing credits. Restore this collection with the account data without issuing additional credits.

## Solution paper links

GitHub sends a signed workflow notification for the registered topic repository. The portal checks the run, paper merge, accepted solution, tag and release metadata before saving the edition and three asset digests in MongoDB. The link update reads no file contents.

- The problem page calls `GET /api/v1/problems/{problemId}/solution-paper?linksOnly=true&view=public` anonymously. This MongoDB-only view adds `doi`, `conceptDoi` and `recordOrigin` to the file information below when verified for this edition. A matching public `bibliography` includes `title`, `publishedOn`, `version` and ordered `authors` with `name`, `kind` (`personal` or `organization`) and optional `affiliation` and `orcid`. Missing metadata does not hide verified files.
- On `GET /api/v1/problems`, a `solutionPaper` summary signals a current solution paper and may contain its version `doi` and `recordOrigin` together. The catalog and details use the same site and release checks. Test DOIs are labeled and link to the verified Zenodo Sandbox record. Filter with `solutionPaper=available` or `solutionPaper=doi`. Both include all statuses unless explicitly filtered. A failed publication query during DOI filtering returns 503.
- On the single-problem endpoint, `linksOnly=true` alone returns only local release information. With both parameters the public view takes precedence. Older servers ignore `view` and still read local links only. The response includes `repository`, `commit`, `tag`, `targetDigest`, `manifestSha256`, `pdfSha256`, `sourceSha256`, `pdfUrl` and `sourceUrl`. The URLs point to the PDF and ZIP in the same GitHub Release. A missing or mismatched edition returns 404.
- Omit both `view` and `linksOnly` to request verified DOI information as well. The [archive skill](https://github.com/the-omega-institute/lean4human-agent-skills/blob/b65b680e67c51164f7fccdbcc3d558b180591645/skills/lean4human-paper-archive/SKILL.md) checks the manifest, actual files and merged manuscript directly against GitHub. The portal has no PDF or ZIP download route for solution papers.

To refresh one problem, a current organization administrator uses a personal NyxID connection with a signed proxy assertion and `account:read` delegation. Send `POST /api/v1/admin/problems/{problemId}/solution-paper/refresh` as JSON with only the required [agentDisclosure](../docs/PRD-agent-disclosure.zh.md). The server selects the repository and version. A successful refresh returns 200 with the saved link metadata. A changed topic or newer release can return 409. Read the current metadata before deciding whether to retry. A provider failure returns 503. Refreshing a link never starts a deposit or a batch update.

When a signed callback processes a public manuscript, the receiver checks the PDF and ZIP against the manifest. It hashes chunks with SHA-256 and MD5, uses anonymous temporary files to inspect the page tree and source, then creates `solution-papers/<sha256>.pdf` and `.zip` in the site's chrono-cdn without overwriting objects. On a cold start it checks the GitHub version and manifest again, verifies existing objects and stops on conflicts. The `solution_files_ready` event confirms both files. DOI issuance requires a separate receipt.

For a new deposit or revision, the publisher checks authorization, reads `paper.pdf` from the same CDN anonymously (`archive_source`) and sends it to Zenodo with a fixed content length (`archive_upload`). It reads at most 8 KiB at a time and verifies length, EOF and SHA-256 before releasing the final chunk. Before publishing, it verifies that the draft contains exactly one complete file and compares its bytes with the approved PDF. The GitHub Release manifest and source ZIP remain part of the edition evidence used for approval and recovery.

## Platform publication on Zenodo

A direct request to run a research skill authorizes the selected task within the contributor’s rights. GitHub-only work uses the original GitHub account, site, repository and frozen target. Keep existing limits and withdrawals. Skip portal login and standing grants. Check contributions and rights for each version. Omit the deposit declaration if the site or skill lacks per-version review.

A GitHub contributor submits the proof and `paper/note.tex` in one pull request. Topic discovery is optional. For files alone the contributor can leave after opening the PR. GitHub-only deposit also requires an explicit instruction in that PR. No Lean4Human account, NyxID call, Zenodo login or browser callback is required. A paper-only supplement follows the topic repository's existing permissions.

For a joint publication, end the TeX file with one comment starting with `% Lean4Human-Zenodo-v1 ` followed by one JSON object. Supply `title`, `abstract`, ordered personal `authors`, `project_contribution` and `ai_use`. Keep `given` and `family` for segmented names. Include each author's `contribution` and optional `orcid` and `affiliation`. This declaration requests CC BY 4.0 publication of this edition by the platform under the [standing project byline](../docs/solution-paper-authorship.zh.md). Use self-reported names and optional ORCID iDs. Do not claim identity verification. Keep personal and files-only releases outside platform deposit.

**Preserve the approved name.** Both `/api/openapi.json` and `/api/nyxid/openapi.json` on this site advertise `"x-lean4human-zenodo-unsegmented-name": true` at the top level. For a mononym, login, pen name or indivisible full name, put the approved text in `family` in its original order, including internal spaces, and omit `given`. For example, use `{"family":"星河","contribution":"Proof"}`. For account submission pair `work.authors[i].name` with the corresponding `work.creators[i].person_or_org` in the same order, e.g. `{"type":"personal","family_name":"星河"}`. Omit `given_name`. An empty string or null is invalid for an omitted field. Both forms may appear in one paper. Sites without this capability can still process approved segmented names. If no lossless representation is available, report the gap, keep the deposit pending and deliver files first only if authorized. Never guess, duplicate a name or use an organization as a substitute. Final consent, rights checks and review still apply to each edition.

For account deposits, set `work.authorship.authors_approved` only after checking that every author’s authorization covers this edition and its intended uses. Explicit delegation can cover revisions without the author reading each draft, subject to the destination’s rules. Never claim a personal review based on delegation alone. The platform still reviews each edition.

**GitHub authority.** After verifying that all authors’ permissions cover this version’s text, conclusions, byline, responsibilities, public identity, CC BY 4.0 license and deposit, the submitting GitHub user comments `/lean4human authorize-doi <PR head SHA> <SHA-256 of private evidence>` on the original PR. The skill may post this instruction under the original submitter’s identity within the existing authority. No additional user action is required. Use a single line in lowercase hex, optionally followed by a standard work event. Keep the original comment. Edited grants, conflicting digests or incomplete reads (ten pages of 100 comments) cannot authorize deposit. To withdraw, the same user comments `/lean4human withdraw-doi`. The platform checks at review detail, approval and before writes. Observed withdrawals are durable. Reconcile requests already sent and report corrections through the topic page. Never post private evidence publicly.

**Account authority.** After the release, the solver sends `work`, `evidence` and `consentRevision` to POST `/api/v1/account/zenodo-editions` and gets an `edition`. An explicit independent grant uses `singleEdition:true` instead of a standing revision. Never downgrade automatically. POST up to 100 `editions` to `/api/v1/account/zenodo-submissions` for a batch handle. GET the same path for progress. Withdraw an edition with POST `/api/v1/account/zenodo-editions/withdraw`.

**Check the original connection.** A signed personal identity can read batches with GET. The four POSTs for registration, withdrawal, submission and resumption also require exactly one live credential for the same person. Personal custom connections use an `account:read` delegation. Registered services may instead forward the person's access token when delegation is absent. A catalog connection carrying only the signed identity can read batches but cannot submit. Keep the existing connection and permissions.

Stop on HTTP 403 during registration. Keep the response’s `error`, `requestId`, site and time. The ID matches the `x-request-id` header. When the proxy CLI omits headers, read `body.requestId` from its error output. Share those details privately with support if needed. Maintainers can look up `zenodo_edition_denied` by request ID. Keep manuscripts, credentials and rights evidence private. Never change grants or retry automatically.

| Registration error | What to check |
| --- | --- |
| `zenodo_participant_required` | Verify `GET /api/v1/me` and delegation on the original personal connection to this site. |
| `zenodo_evidence_required` | Supply the SHA-256 of the private evidence as 64 lowercase hexadecimal digits in `evidence`. |
| `zenodo_publication_permission_required` | Check publication rights for this edition and `work.authorize_publication`. |
| `zenodo_deposit_permission_required` | Check deposit rights for this edition and `work.authorize_zenodo`. |
| `zenodo_byline_required` | Check the byline requirements below. |
| `zenodo_mandate_required` | Check the chosen mandate and its current revision. Never switch automatically to a single-edition grant. |

For joint work set `work.authorship.track` to `joint`. Each personal name must be nonempty and distinct from the platform, project and company names. The final entry of `work.authors` must be exactly `{"name":"The Omega Institute","affiliation":"A project of ChronoAI Pte. Ltd., Singapore"}`. Provide one nonempty `authorship.contributions` entry per author, including the project. Use a zero-based personal author index for `corresponding_author` and describe actual AI use in `ai_use`.

**Review.** Administrators use the paper dashboard. The dashboard and signed personal requests use the same administrator identity. Verify the person and current organization membership on every request. Signed calls use the original NyxID connection and `account:read` delegation. `paper.publication-review` allows `admin` by default. Set `agentRoles:[]` to disable signed reviews or `agentRoles:null` to restore the default. Omit the field to preserve its current value. Any configured claim conditions still apply. Organization keys and service accounts cannot review. GET `/api/v1/admin/publication-reviews`, then `/{id}`, `/{id}/pdf` and `/{id}/tex`. POST to the detail URL with `revision`, UUIDv4 `requestId`, and `action`. Claim for 30 minutes with `claim` or release with `release`. Supply a reason for `hold`, `return`, `reject` or `cancel`. A return can include a same-topic PR. Only after inspecting originals and rights, send `approve` with `rightsVerified:true`, `expectedRightsDigest` copied from the inspected detail's evidence field, and separate review findings in `evidence`. A digest alone cannot establish consent. On 409 recover the original receipt and review the current edition. Agent writes include the role disclosure. Corrections use note-only PRs, a fresh build and a new review without changing the accepted proof or its credit.

If `executionStatus` is `blocked`, `duplicate`, `uncertain` or `checking` and the review is approved, publishing or uncertain, use `resume` at the current revision to reconcile the original request. Wait while `reconciling`. An unresolved publication remains uncertain and must never be resubmitted.

The signed GitHub workflow notification also drives a separate publication process. Verify the accepted proof, merged PR and Release artifacts, then persist one operation per root repository and paper commit. Record the PR submitter separately from the creators and application owner. The latter obtains `deposit:write deposit:actions` via `client_credentials`. Keep the credentials in the API secret store. No personal token fallback.

Configure `ZENODO_BASE_URL`, `ZENODO_CLIENT_ID` and `ZENODO_CLIENT_SECRET` together. Use `https://sandbox.zenodo.org` and its application on staging, and `https://zenodo.org` and its application in production. Missing configuration disables direct publication. Use the same origin for the token, upload, publication and record reads. For file downloads only, a 302 from Zenodo may direct one anonymous HTTPS GET to its CERN download gateway. Never forward the platform token or log the temporary URL. Verify the bytes against the original release. Sandbox records are for testing only.

API replicas share a sealed token in MongoDB's `zenodoClientGrants` per provider and client. Only the replica that claims the current generation may request a token. A local exchange with the production client can invalidate the cluster's token. After an explicit OAuth HTTP 400 or 401 with `invalid_client`, correct the application settings. The next submission or redelivery can obtain the grant. An archive HTTP 401 invalidates only the matching token and permits one immediate return to the same journal with the pinned uploader. Stop on 403, an uncertain exchange or an owner change.

When a verified joint edition cannot obtain the platform grant before batch creation, the worker checks for due releases at startup and every minute thereafter. The timer runs concurrently with regular intake and logs `zenodo_retry_ready` when it can claim work. The inbox lookup index is prepared independently and reports `zenodo_retry_index`. A claim has a three-second database execution limit. Batch acceptance still requires the unique version and batch indexes even if the lookup index is unavailable. Each replica claims at most one per tick. The delays are 1, 5 and 15 minutes, then an hour per retry, up to 12 automatic attempts. After a crash another replica can take over after five minutes. Each attempt checks the original site, provider, signed run, commit, manifest and publication declaration. The timer cannot unlock an unconfirmed exchange or replay an uncertain publication. Older records lack a failure code. Only the original edition of 9220 verified in [#2116](https://github.com/the-omega-institute/lean4human/issues/2116) qualifies for backfill.

Follow `release` across `zenodo_release_intake_failed`, `zenodo_retry_claimed` and `zenodo_release_intake`. A failure logs its code, retry count and delay in seconds. Zero means stop. Each replica logs `zenodo_retry_worker_started` and its enabled flag at startup. A legacy miss logs `zenodo_retry_skipped` with the current reason after readback. A peer may already have completed the work. Stale results use `superseded`. Follow `batch` to `zenodo_publication_result` and verify the public DOI and files after `verified`. Keep consent text, tokens and temporary links out of these logs.

For `zenodo_grant_blocked`, `request_sent=false` means this attempt stopped locally. Outbound calls emit `zenodo_http` with the stage, time to response headers in milliseconds and observed HTTP status. A 403 indicates refusal, a 429 indicates rate limiting and a 5xx indicates an upstream or gateway error. A connection failure or timeout before headers has no status and cannot establish fault. A 200 followed by `zenodo_oauth_invalid_response` means the response could not be read or validated. Check the final file verification even after HTTP success.

For a pre-upgrade first exchange, verify that all old replicas have exited before redelivering the signed GitHub notification. If intake fails with `zenodo_legacy_grant_observed`, confirm there is no batch and the original eight-second request deadline has passed before redelivering that notification again. The server checks the same site, release, run, attempt and unbound legacy generation. New exchanges never unlock on elapsed time alone. Administrators need no token upload.

The default metadata response can include `recordOrigin`, `doi` and `conceptDoi` after the site verifies the public parent record, version, creators, license and the exact archived file set. For new publications that set is `paper.pdf` alone. For historical two-file publications it is `paper.pdf` and `source.zip`. A revision builds on the previous record and keeps the same concept DOI.

The v2 upload journal records the PDF-only plan under the same edition and operation identity. An unfinished two-file job can switch plans only if the journal establishes that the old file initialization request was never sent. Otherwise, preserve the original handle and leave the operation on hold. Reconcile a pending publish by reading only its original record and checking the files specified by the journal that sent it. After a write timeout or HTTP 504, keep the original journal and confirmed objects even across rollbacks. Redelivery resumes the same operation without replaying an unresolved write.

## Link a GitHub account

Register `PUBLIC_BASE_URL/api/auth/github/callback` on the GitHub App using the NyxID sign-in origin. Configure `GITHUB_APP_CLIENT_ID` on the API and inject `GITHUB_APP_CLIENT_SECRET` from the deployment secret store. The API uses [GitHub App user authorization](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app) and checks the account with `GET /user`.

Sign in to NyxID, open **Account**, and select **Link GitHub and authorize queries**. Complete GitHub authorization in the same browser. When you publish a problem, review a source or verify a proof, the site can use your quota for public repository reads. If your existing link has missing or expired credentials, relink the same GitHub account to keep your attribution. Unlink first only to switch GitHub accounts. Sign in again if your NyxID session lacks a verified issuer.

- `POST /api/auth/github/start?lang=en&delegate=true&renew=true` returns `{authorizeUrl}` and requests `offline_access`. Both flags must be true or the API returns 400. The callback verifies the same session and atomically consumes the ten-minute state before exchanging the code with S256 PKCE. Success redirects with `github=linked`.
- `GET /api/auth/github/identity` returns `enabled`, `identity` (`{githubId, login}` or `null`), `delegation`, `renewRequested`, `accessExpiresAt` and `refreshExpiresAt`. Times are Unix seconds or `null`. Delegation is `none`, `temporary`, `renewable`, `expired` or `unavailable`. When GitHub issues only a usable access token despite a renewal request, the status is `temporary` with `renewRequested=true`. Reading status never renews access.
- `DELETE /api/auth/github/delegation` stops personal queries and keeps the link. `DELETE /api/auth/github/identity` removes the link. Both return 204 on success. All writes require the public origin. [Account page](../web/src/GitHubAccount.tsx) · [HTTP reference](src/github.rs)

The MongoDB collection `githubIdentities` has unique indexes for the verified NyxID pair `(issuer, subject)` and the decimal GitHub account ID `githubId`. Proof attribution uses the current link. The login is display text. The `readGrant` field references encrypted access and refresh credentials in `githubOAuthStates`. The OAuth client secret derives a dedicated encryption key. The ciphertext binds the deployment, client, both identities and expiry. Access lasts up to eight hours and refresh credentials last up to six months, subject to shorter provider deadlines. Only the first eligible read after expiry requests renewal. Replicas claim each version at most once and never replay an uncertain exchange. The TTL index removes expired records.

An App-signed `github_app_authorization` revocation on `/api/github/webhook` suspends delegated reads for the sender while preserving attribution. As delivery can lag behind reauthorization, the next eligible request uses the [app-authenticated token check](https://docs.github.com/en/rest/apps/oauth-applications#check-a-token). HTTP 200 restores only the same authorization if the suspension marker still matches. HTTP 404 invalidates that grant. Any other result keeps delegation suspended.
