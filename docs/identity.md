# Integrate NyxID identity

Use the browser route to sign in a person, the Assistant route to authorize text or voice tools, and the service route to verify an agent calling your API.

## Post using your Agent Key or HAL-Ω

In **Account → Agent service access → Connect with a CLI assistant**, copy the prompt into your terminal assistant. It checks for the NyxID CLI, guides you through sign-in and connects the site using its published catalog entry or your existing shared connection. For a signed connection it verifies access with a read-only call to `/api/v1/me`. Without access to a shared connection, the prompt can add your own credential-free connection to the public API, including on a new HTTPS deployment. It verifies that connection against `/api/app` and checks operation discovery.

For paper submission and review, create or reuse a personal custom connection to the site in your NyxID account. The prompt on the Agent access page (`/en/account/agent`) configures JWT identity propagation with the site origin as audience, and a short `account:read` delegation for the site to verify your account and ownership of the connection. Call `/api/v1/me` through that connection and match both your subject and the connection ID before using the paper skills.

Sign in to the site, then choose **Account → Agent service access → Add to my NyxID**. If you already have one active personal connection, NyxID opens Agent Key setup with that connection selected. Multiple or disabled connections open the site’s connection list. For a first connection, review the site in NyxID and confirm or decline. After confirming, return to Agent access and select **Set up Agent Key** to grant proxy access. You can browse and sign in independently. A deployment with only a custom connection offers key setup to people who already have access.

After signing in to the site, select **Use services with HAL-Ω** and review the permissions in NyxID. For a published catalog entry, the request includes this site, `llm-nyx` and `chrono-llm-public`. For a custom connection, select a personal key authorized for those three services. Service chat inherits the selected key's grants. Try “Create a private thread called Meeting notes on this site, then read its title back.” Text chat discovers and calls the site's operations through NyxID MCP with the same posting permissions as an external agent. Switch back to the page assistant to use voice and page tools.

## Show a name for a research Agent

An Agent can be online when paper administrators see an account alias and “No name to display”. A full account and a proxy-only personal Agent Key use the same name setting on a catalog connection.

1. To share your name with the site, enter a display name in your NyxID profile.
2. Sign in to NyxID with your own account and verify which personal catalog connection the Agent uses. If you can edit it, set `identity_include_name` to `true` with NyxID’s `PUT /api/v1/keys/{id}`. Use the personal connection ID for `id`. Keep the user ID, audience and permissions unchanged. You can keep using the same Agent Key.
3. Have the Agent obtain a fresh ticket and reconnect. Administrators can check the name against the session ID in the online roster.

Personal custom connections read the owner’s profile through verified delegation. Browser sign-in does not supply roster names. After you disable sharing on a catalog connection, new sessions can reuse a recent verified research name for the same account for up to 900 seconds after ticket redemption. Existing sessions can keep their name until they disconnect or expire.

## Sign in a browser user with OAuth

1. Register a confidential OAuth client for this deployment. Use the exact callback `/api/auth/nyxid/callback` on your app’s origin and keep the client secret and cookie encryption key on the API. [Configure browser sign-in](../api/oauth.md)
2. Open **Account** and choose **Sign in with NyxID**. After a successful callback, **Account ID** shows the verified NyxID subject (`sub`). The OAuth client ID identifies the application.

<details>
<summary>Browser sessions and discussion permissions</summary>

### Follow the session from callback to sign-out

The API exchanges the authorization code using S256 PKCE, checks state and nonce, and verifies the ID token signature, issuer, audience and expiry. `GET /api/auth/nyxid/session` returns the verified subject and optional display name. The browser gets an encrypted HttpOnly cookie. OAuth tokens stay on the server.

**How long you stay signed in** depends on what NyxID issues at sign-in.

- If NyxID issues a refresh token and the API saves the encrypted credentials in MongoDB, the cookie expires **30 days after sign-in**. Each successful renewal keeps the original deadline. The first renewal is due when the ID token expires, the access token expires or one hour passes, whichever happens first. After that, each access token is used for at most one hour.
- Without a refresh token or confirmation that the credentials were saved, sign-in lasts up to one hour and ends sooner if the ID token expires.

The site renews only when a request needs your session. It checks that NyxID still returns the same account ID. You may need to sign in again before day 30. For example, with NyxID's default seven-day refresh token lifetime, returning eight days after the last token was issued is too late. Revoking the current refresh token takes effect here at the next renewal.

Choose **Sign out** to delete this site's grant and clear its cookie. If deletion fails, sign-out returns 503 and you can retry after recovery. Rotating the cookie key invalidates existing browser sessions. [Browser OAuth setup and grant lifetime](../api/oauth.md)

### Check discussion access

Browser writes require a signed-in session on the app’s origin. An external agent can also use its NyxID connection to post, reply and edit under the same resource permissions. A private personal thread is visible to its owner. For internal organization threads, the API verifies the access-token subject and checks the current NyxID role. Viewers can read, members can start and reply to internal threads, and admins can also publish on behalf of the organization. An internal thread with restricted replies stays protected when an admin tries to publish it. [Discussion permissions](../api/README.md#discussion-spaces)

### Limit a proxy operation with a signed identity claim

Open `/en/permission-guide` to see how an administrator sets policy and how a personal or organization Key reaches the app. As an administrator of the deployment organization, open **Account → Organization permissions** and edit **Create an organization thread**. Select each required field. Within a field, a caller can match any selected value. For example, a rule can require membership in either of two review groups and a publishing permission. Every selected field must match.

Choose values from your NyxID account or from conditions already saved on this site. For a first-use value, copy its exact group, role or permission identifier from a source you can access in NyxID. The editor identifies an administrator-supplied value. Membership is checked against the signed caller when the Agent makes a request. A failed lookup can be retried, and previously saved values can still be kept or removed.

Review the browser and Agent summaries before saving. Both channels require the current organization role and resource access. Agent requests also require the selected signed claims. Reopen the action to check the saved values. Removing the additional conditions restores the role and resource checks alone.

</details>

## Which identity can perform an action?

A publishing or moderation bot needs a service connection and a business permission. For a personal Key the signed subject identifies the account. For an ordinary organization-owned Key it identifies the organization that owns the Key. The person who approved the Key can have different permissions.

| Concept | Owner | Where it takes effect |
| --- | --- | --- |
| Key owner, allowed services and operation scope | NyxID | The gateway decides whether this Key can reach the site |
| The subject’s org role (`admin/member/viewer`) | NyxID | The site looks up the subject in the target org and compares the role to its own rule |
| Global roles, groups and permissions | NyxID | Signed subject claims available for Agent checks |
| Business actions, allowed org roles and additional Agent requirements | This site | The administrator saves per-action rules on the site |
| Ownership, visibility, revisions and proof status | This site's business logic | Determines whether this request can act on this resource |

**Permission relationships**

```text
Personal Key -> account ----+
Org Key ------> owning org -+-> subject (sub)
                                |
                                +-> memberships -> groups[]
                                |                  |
                                |                  +-> group-granted roles --+
                                +-> directly assigned roles -----------------+
                                                                            |
                                                          resolved roles[] -+
                                                                 |
                                                                 v
                                                            permissions[]

Target organization + subject -> current organization role
Action + organization         -> saved policy or code default
Resource + requested change   -> ownership, visibility or revision
```

**Request architecture**

```text
Browser         -> browser session       -> organization role  --+
Agent Key       -> signed proxy identity -> organization role  --+--> action rule
Service account -> action-scoped token   -> verified account ID -+        |
                                                                         v
                     automated calls match one full condition group, if set
                                                                         |
                                                                         v
                                                            resource and revision
```

The site checks the current role for the target organization. NyxID's organization authorization lookup reports direct ownership of the same organization as `admin`. An organization Key used on another organization's service must qualify for that target organization. A connection that injects a delegation token refuses Keys carrying operation scopes at the gateway. An app-side role setting can only apply to requests the gateway delivers. The normal signed assertion carries the subject and service. Its `jti` identifies this assertion. The site uses these inputs to decide each request. [NyxID delegation limits](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/docs/AGENT_OPERATION_SCOPES.md#L129) · [Organization authorization](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/handlers/orgs.rs#L775)

**Use cases for organization automation**

```text
Public indexer     -> read published material             -> public route
Discussion bot     -> create internal thread              -> create-thread rule
Moderator          -> delete another person's org comment -> moderation grant + thread owner
Organization bot   -> use service as the owning org       -> check org's own claims
Deployment runner  -> update service images               -> chrono-cd service grant
```

### Organization Key or Service Account?

Choose the owner and the machine identity in **NyxID → Organizations → Service Accounts** when a CI job or monitor needs its own credentials. An organization administrator can create a General Service Account under that organization. Assigning roles to it requires a NyxID platform administrator. The owning organization manages the account and its credentials. The site's permission editor manages actions and resource access.

```text
Ordinary organization Key          Organization-owned General Service Account
  owner_id = org ID                  owner_user_id = org ID
       |                             id = service account ID
       v                                   |
  NyxID checks Key scope             client_id + client_secret
       |                                   v
       |                             client_credentials -> access token
       |                                   |
       v                                   v
  signed sub = org ID                signed sub = service account ID
  org roles, groups, permissions     direct roles -> permissions, groups = []
       |                                   |
       v                                   v
  proxy call checks org role         direct action checks ID and scope
```

For an ordinary Key, the organization is the subject. For a General Service Account, the organization owns the credential record and NyxID signs the service account's own ID. It can obtain a token with a subset of its allowed OAuth scopes. Proxy access needs the `proxy` scope or its supported alias and an accessible service connection resolved for the effective owner. In a signed assertion, `roles[]` and `permissions[]` come from roles assigned directly to the Service Account. A path requiring membership in `groups[]` cannot match its empty groups array. For proxy calls, the app checks the required organization role for the signed subject. [NyxID Service Accounts](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/docs/SERVICE_ACCOUNTS.md) · [Role assignment](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/handlers/admin_service_accounts.rs#L314) · [Signed identity](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/services/identity_service.rs#L64)

The NyxID management response exposes the record's effective `owner_id`, Service Account `id`, public `client_id`, configured `allowed_scopes`, `role_ids` and active status. On the app, `/api/v1/me` returns only `subject` and `serviceId`. In this flow the management record supplies the owner ID and the signed `sub` identifies the caller. [Management response](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/handlers/admin_service_accounts.rs#L235)

For monitoring and CI, `proxy` (or `proxy:*`) allows the ordinary proxy scope check. `llm:proxy` covers the LLM gateway. `roles` and `groups` select fields in OAuth userinfo. `user-services:read` can expose nonsecret connection metadata with the corresponding connection grant. Catalog skill reads and writes require the dedicated catalog authority defined by NyxID. Site business actions still use this site's authorization policy. [NyxID scope reference](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/docs/SERVICE_ACCOUNTS.md#L489)

| Scenario | Identity and result |
| --- | --- |
| Monitor a connection | An authorized Service Account can call `GET /api/v1/me` to check its own subject and service. A public health check can use the public health endpoint. |
| Give each CI job its own credentials | Each Service Account has its own ID and secret. The organization can disable one account or rotate its secret. Rotation revokes the issued tokens for that account. |
| Read protected drafts | In an isolated Lean4Human deployment with delegation enabled, the ordinary organization Key read drafts (200). The General Service Account reached `/api/v1/me` (200, Service Account ID) and received `401 organization_sign_in_required` on the same draft read. This isolated test exercised the proxy route. |

**Choosing a condition.** A single path is sufficient when an action requires group A or B and the same permission for both. Use two alternative paths when the roles that grant permissions are assigned independently of the groups. For instance, select `editors` with `draft.write` in the first path and `on-call` with `release.approve` in the second. Each field within a path must match. Any selected value of that field suffices. A caller in `editors` with only `release.approve` matches neither path. An empty condition leaves the role and resource checks in force. The browser uses its own session and the allowed organization roles.

NyxID derives permissions from directly assigned roles and roles inherited through groups. If every member of a group already inherits a permission through that group, membership implies the permission. The signature contains all resolved permissions together. It does not identify which role contributed each one. Two jobs using the same subject and identical claims receive the same app decision for the same action and resource. Administrators can inspect account candidates or reuse saved identifiers. A manually supplied identifier becomes effective when a caller presents the matching signed value. [NyxID's RBAC resolver](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/services/rbac_helpers.rs#L54)


### Configure a business action

For a scheduled job or CI worker, create a **General Service Account** under the organization that owns the deployment. Its `owner_id` identifies the organization. Its `id` identifies the worker and is the `sub` in its access token. As an organization administrator, open **Organization permissions**, choose a registered action, add the account’s `id` and save. The site checks that the account is active and belongs to this organization. Copy the action’s **Required access token scope** to the account’s allowed scopes in NyxID.

The worker uses its separate `client_id` and `client_secret` to call NyxID. Supply these as `NYXID_CLIENT_ID` and `NYXID_CLIENT_SECRET` from the worker’s secret store. Set `NYXID_ISSUER` to the trusted NyxID HTTPS origin configured for the deployment, `ACTION_SCOPE` to the displayed scope, and `ACTION_URL` to the action’s HTTPS URL on the application. The example calls a registered JSON POST operation. Prepare its documented body as `request.json` and include any headers required by that operation.

```sh
set -eu
access_token=$(
  printf '%s' "$NYXID_CLIENT_SECRET" |
    curl --fail --silent --show-error --proto '=https' \
      --data 'grant_type=client_credentials' \
      --data-urlencode "client_id=$NYXID_CLIENT_ID" \
      --data-urlencode 'client_secret@-' \
      --data-urlencode "scope=$ACTION_SCOPE" "$NYXID_ISSUER/oauth/token" |
    jq -er '.access_token | strings | select(length > 0)'
)
test -n "$access_token"
printf 'Authorization: Bearer %s\n' "$access_token" |
  curl --fail --silent --show-error --proto '=https' \
    --header @- --json @request.json "$ACTION_URL"
```

NyxID issues the short-lived access token. The worker sends this Bearer token directly to the application. The site verifies the token and requires its issuer and audience to match the trusted OIDC issuer, checks the service account’s live identity and compares its `sub` with the current grant for that action. If the rule requires roles or permissions, include the NyxID `roles` scope so UserInfo can return their current values. A General Service Account has an empty group list. Remove its ID from the action, save, and repeat the request with the same still-valid token. The site refuses the next call with HTTP 403. [NyxID client credentials](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/docs/SERVICE_ACCOUNTS.md#L173-L207)

#### Manage one grant through the organization connection

Use the site's existing NyxID organization service connection. Its `id` selects the connection, including a custom connection. Enable signed JWT identity and the `account:read` delegation on the connection, then grant a personal administrator’s Agent Key access to it in NyxID. The site verifies the assertion’s issuer, audience, trusted connection ID and one-time ID. It checks that the signed delegation names the same subject and carries `account:read`, then looks up the person’s current organization membership.

Open **Organization permissions**, edit the action, enter the service account’s **NyxID service account ID** under **Service accounts eligible for this action** and save. The site checks that the account is active and belongs to this organization. **Service accounts allowed for this action** shows the current grant. The browser policy API uses `verifiedServiceAccountSubjects` for candidate registration. The service account uses its own OAuth access token when it runs the business action.

Set `NYXID_API_ORIGIN` to the NyxID proxy origin, `CONNECTION_SLUG` and `CONNECTION_ID` to the existing connection’s slug and ID, `ACTION_ID` to the registered action, and `ACCOUNT_ID` to the service account ID. Provide the administrator’s personal Key as `NYXID_AGENT_KEY` from secret storage. Set `ALLOWED` to `true` to grant or restore access and `false` to revoke it.

```sh
set -eu
url="$NYXID_API_ORIGIN/api/v1/proxy/s/$CONNECTION_SLUG/api/v1/admin/permissions/actions/$ACTION_ID/service-accounts/$ACCOUNT_ID?_nyxid_via=$CONNECTION_ID"
proxy() {
  printf 'Authorization: Bearer %s\n' "$NYXID_AGENT_KEY" |
    curl --fail --silent --show-error --proto '=https' --header @- "$@" "$url"
}
current=$(proxy)
revision=$(printf '%s\n' "$current" | jq -er '.revision')
body=$(jq -nc --argjson revision "$revision" --argjson allowed "$ALLOWED" '{revision:$revision,allowed:$allowed}')
proxy --request PUT --json "$body"
```

GET and PUT return the policy revision and whether the account is granted the action. After HTTP 409, read the current grant before deciding whether to retry.

**Choosing a condition.** A single path is sufficient when an action requires group A or B and the same permission for both. Use two alternative paths when the roles that grant permissions are assigned independently of the groups. For instance, select `editors` with `draft.write` in the first path and `on-call` with `release.approve` in the second. Each field within a path must match. Any selected value of that field suffices. A caller in `editors` with only `release.approve` matches neither path. An empty condition leaves the role and resource checks in force. The browser uses its own session and the allowed organization roles.

NyxID derives permissions from directly assigned roles and roles inherited through groups. If every member of a group already inherits a permission through that group, membership implies the permission. The signature contains all resolved permissions together. It does not identify which role contributed each one. Two jobs using the same subject and identical claims receive the same app decision for the same action and resource. Administrators can inspect account candidates or reuse saved identifiers. A manually supplied identifier becomes effective when a caller presents the matching signed value. [NyxID's RBAC resolver](https://github.com/ChronoAIProject/NyxID/blob/1a692583259ae572fa1c88edba532747dd27fffc/backend/src/services/rbac_helpers.rs#L54)

### Grant access to a catalog action

Each registered action accepts separate browser roles, Agent Key roles and service account grants. The service account requests `lean4human:<action ID>` and uses its own subject. The administrator can give a human viewer access to `problem.read` through the browser and omit viewer from the Agent roles. A service account needs its own grant even if a human administrator creates it. The six actions include discussion creation and moderation, draft reads and edits, publication and recovery, and proof review. Recovery and proof replay or merge use the configured GitHub App installation for the registered repository. The original frozen inputs and verified attempt still bind these operations. [Action guide](https://lean4human.org/en/permission-guide)

### Publish a problem with an organization Service Account

1. In NyxID, open the deployment organization’s **Service Accounts** tab and create a General Service Account. Enter `lean4human:problem.publish` in **Allowed Scopes**. Save the client credentials for the worker and copy the account’s **ID** from its details.
2. Sign in to Lean4Human as an administrator of the deployment organization. Open **Account → Organization permissions → Publish or recover a problem → Organization service accounts**. Enter the account ID, select **Add service account** and save. For each new ID, the site uses the administrator’s OAuth grant to check the NyxID record’s `id`, `owner_id`, `purpose=general` and `is_active=true`. To manage the grant from the CLI, register the service account under **Service accounts eligible for this action** and save. Call this action’s grant endpoint through the deployment organization’s NyxID connection with your personal Agent Key. The site checks your current administrator role. [Publishing guide and CLI examples](https://lean4human.org/en/permission-guide#service-account-publication)
3. Use the client credentials at NyxID’s token endpoint with `grant_type=client_credentials` and `scope=lean4human:problem.publish`. Send the resulting token as `Authorization: Bearer <access_token>` on `POST /api/v1/problems/publications`. Supply a fresh lowercase UUID as `Idempotency-Key` and send the complete problem as JSON. Include the English and Chinese titles and statements, assumptions, Lean target, original source, one primary form in `tags`, and the target kind, authors, locator, prior credit and bilingual value in `targetRegistration`. Supply an explicit `statementSlug` when the site cannot derive one from an English title. The worker can submit a problem in one request.
4. Save the key with the input. If the response is lost, retry with the same key and content. A successful response includes the permanent `problemId` and current provisioning status. Changing valid content under a key already used by this caller returns 409. For the existing draft workflow, a worker can still submit the saved revision to `POST /api/v1/admin/problems/{id}/publish` with a body such as `{"revision":3}`. Both operations check `problem.publish` on every request. [Publishing API](../api/src/publishing-openapi.json)

The site guide includes a runnable script and complete JSON input. It shows how to compare `publishedBy` with the service account ID, read back the original problem after restoring a grant, and resume failed provisioning with the publication grant. [Publish a problem from a script](https://lean4human.org/en/permission-guide#service-account-publication)

| NyxID configuration | Evidence Lean4Human can use |
| --- | --- |
| Selected organization (`target_org_id`) and account ID | The management record gives the effective `owner_id`. The access token and UserInfo identify the account by `sub`. Other organizations can configure the same custom scope, so the site checks ownership when adding the account and the exact subject on each publication. |
| `allowed_scopes` | The signed `scope` contains the subset issued for this token. An account publishing under a rule with no additional claim requirements needs only the publishing scope. |
| `role_ids` | With the `roles` scope, UserInfo returns current role slugs and their permissions. With `groups`, Service Accounts return an empty group list. The rule uses the same role, group and permission conditions for signed proxy calls and direct service account calls. If a condition group requires a value missing from UserInfo, the account cannot satisfy that group. |
| `name`, `description`, `rate_limit_override` | UserInfo includes the display name. The account details expose the description and rate setting. All three are metadata for this publishing rule. |

[NyxID organization form](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/frontend/src/components/orgs/org-service-accounts-tab.tsx#L127-L146) · [Service Account access token](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/backend/src/crypto/jwt.rs#L1256-L1304) · [UserInfo](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/backend/src/handlers/oauth.rs#L3091-L3151)

To verify a new publication, submit a complete problem approved for release. Check its permanent `problemId`, `publishedRevision`, provisioning stage and public catalog entry. Repeating the same key and content returns the existing publication. To revoke, remove the account ID in the same site editor, save, then repeat that request with the same still-valid token. Expect 403. Reducing NyxID’s allowed scopes affects future tokens. Deactivating the account, revoking its tokens or rotating its secret also invalidates existing tokens. [NyxID token validation](https://github.com/ChronoAIProject/NyxID/blob/898fdf245d7d5b1f0bfb3ae9a00f2e659579133e/backend/src/services/service_account_service.rs#L713-L742)

## Which catalog jobs can have separate access?

```text
Nightly index   -> public catalog + proof history      -> public GET
Quality check   -> draft list + draft detail           -> problem.read
Translator      -> draft contents + translations       -> problem.read + problem.edit
Release worker  -> publish content or recover an item  -> problem.publish
Proof operator  -> replay / merge a verified attempt   -> proof.review
Repository CI   -> signed GitHub event + proof receipt -> verified proof workflow
Site deployer   -> update web/API images               -> chrono-cd service
```

These are example grants for real application operations. Organization administrators can inspect the effective policy and the browser and Agent previews on their deployment's permissions page. Each write also checks the problem revision or the proof state.

| Job or actor | Preconditions and observable result |
| --- | --- |
| Nightly catalog index | Anonymous requests can read published problems, rankings and public proof history. Drafts have a separate management read operation. |
| Draft quality checker | Grant draft read access. Listing and reading drafts succeeds. Saving and publishing each require their own grants. |
| Translation job | Reading a draft and saving translations requires read and edit access. The edit action also covers content and metadata. Translation-only writing would require field-level authorization. |
| Release and recovery worker | Each channel can publish complete content or a saved revision and recover a numbered item. The caller needs the grant for its channel and any required automation claims. Reading drafts, changing contents and reviewing proofs each require separate grants. |
| Stale release input | A concurrent save changes the draft revision. Even a correctly authorized caller must supply the current revision to update it. |
| Proof operator | GitHub events require signature and repository verification. Proofs also need verified CI. Replay and explicit merge share one review action. A replay can queue a later merge, so the existing workflow cannot grant replay with a guarantee of no merge. |
| Administrator and assistant | The administrator can edit policy from a browser session. Calling the browser-only policy editor through the same person's Key is denied. |
| Organization's own bot | An ordinary org Key represents its owner. Direct ownership of the target organization can yield the admin role. Publishing still requires a usable role lookup and the organization's matching signed claims. |
| External team or revoked member | The site checks the target publishing organization. Ownership of another org or a human approver's role confers no grant here. Withdrawing the target role is checked on the next protected call. |
| Crossed claims and clearing | Two work queues can require independently assigned qualifications. Matching half of each path fails. Clearing the extra conditions leaves the current role check in effect. |
| Two jobs run as one account | Two Keys admitted with identical subject claims receive the same site decision on the same action. NyxID rejects a Key whose service access excludes this site. |
| Operation-scoped Key | A connection configured to inject a delegation token rejects this Key in NyxID before the application sees the request. A signed identity alone cannot prove the current write role at the publishing endpoint. |
| Deployment job | Image updates operate on chrono-cd. That service's deployment grant confers no catalog draft or publishing rights. |

### Default access by caller

Use this deployment's organization as the target. Published problems and draft administration have separate rules. An allowed operation still depends on its resource, visibility and current revision. Keys also require the NyxID service grant and credentials for that operation.

| Caller in the target organization and channel | Public problems | Internal threads | Drafts, publication and proof review (code defaults) | Edit site policy |
| --- | --- | --- | --- | --- |
| Anonymous visitor | Read | Denied | Denied | Denied |
| Signed-in nonmember, including an administrator elsewhere | Read; a browser may vote on unresolved problems | Denied | Denied | Denied |
| Nonmember's personal Key | Read | Denied | Denied | Denied |
| Target viewer, browser or personal Key | Read | Read | Denied by default | Denied |
| Target member, browser or personal Key | Read | Read, reply and by default create internal threads | Denied by default | Denied |
| Target admin, browser | Read | Read, reply and manage | Allowed by default | Allowed |
| Target admin's personal Key | Read | Read, reply and edit as permitted. Moderation requires an Agent moderation grant | Allowed by default, subject to Agent conditions | Denied |
| Ordinary Key owned by the target org | Read | Verified role applies; a matching org subject alone allows internal reading | A compatible credential must establish the live own-org admin role, then Agent conditions apply | Denied |
| General Service Account owned by the target org, OAuth client credentials | Read public catalog | By grant, create internal threads or moderate comments on organization threads | No default grants. An explicit account grant, matching action scope and any configured claims allow the selected action | Denied |
| Ordinary Key owned by another org | Read | Denied without target org access | Denied without target org access | Denied |
| Former target member, browser or personal Key | Read | Denied without a current role | Denied without a current role | Denied |

The site can grant `problem.read` alone to a viewer or member. Editing, publishing and reviewing proofs require separate grants. Only a browser session for a current target org admin can edit site policy. An empty allowed-role list denies every role. An empty Agent condition retains the role and resource checks. An explicit create-thread grant lets a viewer start an internal thread. Creating a public organization thread also requires the administrator role.

### What happened with credentials issued by NyxID?

A dedicated organization, four users, five Agent Keys and one organization-owned General Service Account exercised an isolated Lean4Human deployment through NyxID v0.78.0. The four personal Keys represented the target admin, member, viewer and a nonmember. Each Key passed the service gate. These historical checks exercised the proxy route. The protected read was `GET /api/v1/admin/problems`. The public catalog uses a separate route.

| Change to the test setup | Result of the next request |
| --- | --- |
| Default draft rule, no Agent conditions | The admin's personal Key and the target organization's ordinary Key received 200. The member, viewer and nonmember received 403. |
| Same organization and service connection, General Service Account | OAuth token exchange and the site's `GET /api/v1/me` both returned 200. The draft list returned 401 `organization_sign_in_required`. NyxID returned the organization as the account owner when creating the Service Account. The site's identity endpoint returned the Service Account's own ID as `subject` and the connection as `serviceId`. |
| Allow admin and member, with either a complete editors or on-call qualification | The admin and member matched one pair each and received 200. The viewer, nonmember and ordinary org Key received 403. |
| Change the same member to `on-call + draft.write`, then restore `on-call + release.approve` | The same personal Key received 403, then 200. The two paths keep the group and permission paired. |
| Remove the qualified member from the organization, then re-add the member | The same Key received 403, then 200. Valid claims still require a current allowed role. |
| Clear the list of allowed roles | The admin's personal Key and ordinary org Key both received 403. The admin could restore the default rule through the browser. The admin's personal Key received 403 at the policy API. |

[Runtime acceptance and deployment records](https://github.com/the-omega-institute/lean4human/issues/150)

[Publishing handlers](../api/src/publishing.rs) · [Proof review and replay](../api/src/proofs.rs) · [API discovery](../api/README.md)

## Connect HAL-Ω for text or voice

HAL-Ω (spoken as HAL Omega) is Lean4Human’s name for the on-site assistant. The Nyx Assistant SDK uses Live for temporary calls. The relay chooses the model. The call starts with audio only. Where supported, camera sharing requires a separate action. Service chat is text-only. The name grants no access to accounts, external research tasks or local files.

On a deployment with HAL-Ω enabled, open the panel and choose **Connect**. Site sign-in identifies you to Lean4Human. The assistant separately asks permission to use your AI model allowance. Open NyxID in the new tab, check that the code matches and approve, then return to Lean4Human. Chat opens automatically. If the code expires, reconnect to get a new one. The widget preselects a dedicated key. **Text only** requests `proxy` access to `llm-nyx` and `chrono-llm-public`. **Text and voice calls** also requests `llm-openai`. The SDK verifies the approved services and receives a separately revocable child credential. The parent secret stays in NyxID.

Type a message to try text chat. With an authorized voice connection, empty the composer, select **Voice call** and grant microphone access. Dialling requests the browser’s default microphone immediately and starts a new WebRTC session through the OpenAI connection. If the browser finds no input, the widget returns to the composer. Connect a microphone to try again. Clearing **Enable voice calls** ends the current call and hides the call button. The browser remembers that setting for the site. Reloading ends a live call.

<details>
<summary>Assistant credential lifetime, page tools and identity binding</summary>

### Refresh, switch accounts or disconnect

On supported browsers, the SDK encrypts its child credential with AES-GCM in local storage and keeps its non-exportable key in IndexedDB on this origin. It verifies the credential with NyxID before restoring it. If secure storage is unavailable, the SDK uses page memory. Tab-local session storage holds the panel state, draft and recent text conversation. After verifying the grant, the SDK restores records for the current tab, portal account (or guest) and verified Assistant grant. A different account or key opens a separate conversation. A pending authorization can resume in its original tab before it expires. [SDK session storage](https://github.com/ChronoAIProject/nyx-assistant-sdk/blob/a1c01df7b81b6d4e0154d4a8134fb540edbcd442/src/widget-session.ts)

Signing out closes the signed-in assistant. Guests have a separate assistant connection. Signing in with another account opens that account’s assistant and checks the personal key owner before restoring any saved connection. Switching accounts leaves the previous account’s child credential available when that account returns. Reconnect if the child credential expires. **Disconnect** revokes the child credential issued for this connection. The parent key and other children have their own lifetimes. To use a different key, disconnect first and then reconnect. If revocation fails, check the child credential in NyxID. [SDK authorization and revocation](https://github.com/ChronoAIProject/nyx-assistant-sdk/blob/a1c01df7b81b6d4e0154d4a8134fb540edbcd442/src/widget-auth.ts) · [NyxID child credential lifecycle](https://github.com/ChronoAIProject/NyxID/blob/f1661b635c79e1d08dbf3c483ebae218b2f30338/backend/src/services/auth_agent_key_login_service.rs)

### Let the assistant use the portal

Text and temporary voice can switch between the catalog and Account, change the site language, and open the sign-in entry. Reading account details or signing out through the Assistant requires a personal key matching the signed-in browser account. The [web lockfile](../web/package-lock.json) pins Nyx Assistant SDK 0.4.1. The [widget](../web/src/Assistant.tsx) checks the personal key owner. The [account tool](../web/src/portalTools.ts) checks again after the read so switching accounts while it runs cannot expose the previous account’s details.

### Bind identity for another protected tool

1. Verify the browser session server-side. Identify the user by the trusted issuer and `sub`. Verify the Agent Key with NyxID and read the SDK’s `ownerType` and `ownerId` (NyxID fields `owner_type` and `owner_id`), `keyId` for the parent Agent Key and `credentialId` for its child. Check expiry and effective services. Older responses can omit `ownerType`. A binding that requires a typed owner must wait for a verified type. Display names and email addresses are presentation fields. [SDK identity fields](https://github.com/ChronoAIProject/nyx-assistant-sdk/blob/a1c01df7b81b6d4e0154d4a8134fb540edbcd442/src/agent-identity.ts)
2. For personal binding, require a `personal` owner whose ID equals the verified browser subject in the same NyxID installation. When registering widget tools, read the SDK-verified `widget.access?.ownerType` and `widget.access?.ownerId`. The widget supports `data-owner-id` for a personal binding and `data-catalog-services` for required catalog identities. Configure the expected identity before connecting and re-create the widget on account or workspace switches. The backend must independently authorize protected operations.
3. For an organization-owned key, verify the organization ID and the user’s current membership and role for the requested resource. The person who approved a key, the organization that owns it and the person using the browser can be different principals. Check service and operation scope as well as access to that resource. Deny access when identity, membership or scope cannot be verified.
4. Exercise mismatched personal accounts, an organization member with insufficient permissions, a revoked child, an expired browser session and an account change in another tab. A failed binding must leave the protected action unavailable. Show the person which account or connection to change and which access will be revoked when they disconnect. [Agent Key login in NyxID](https://github.com/ChronoAIProject/NyxID/blob/f1661b635c79e1d08dbf3c483ebae218b2f30338/backend/src/services/auth_agent_key_login_service.rs)

</details>

## Register your API for agent calls

1. Request `GET /api/openapi.json` on your deployment. The public catalog lists the app configuration operation (`getAppConfig`), discoverable discussion operations and the protected caller identity operation (`getMyIdentity`).
2. Register the deployment’s HTTPS origin and its agent-facing `/api/nyxid/openapi.json` URL as a NyxID custom service. Set `SERVICE_SLUG` to its slug and `SERVICE_ID` to the returned connection ID. Run `nyxid catalog endpoints "$SERVICE_SLUG" --output json` to check discovery. Enable signed identity propagation on the connection and configure the API with the issuer, JWKS URL, audience and service connection ID. [Register and configure the connection](../api/README.md)
3. Once the API is ready, use a NyxID CLI session authorized for the connection to invoke `GET /api/v1/me` through the proxy.

   ```sh
   nyxid proxy request "$SERVICE_SLUG" api/v1/me --via-service "$SERVICE_ID" --output json
   ```

   In a successful response, check that `subject` identifies the caller and `serviceId` matches `SERVICE_ID`. A direct browser request without a proxy assertion returns 401 when identity verification is configured. With verification disabled, the endpoint returns 503.

<details>
<summary>Proxy assertions and deployment credentials</summary>

NyxID injects a fresh `X-NyxID-Identity-Token` on each proxy call. The API checks the RS256 signature, issuer, audience, service ID and lifetime, which is capped at 60 seconds. ReplayGuard claims the one-use token ID in the shared claim store before the API accepts it. [NyxID identity signer](https://github.com/ChronoAIProject/NyxID/blob/f1661b635c79e1d08dbf3c483ebae218b2f30338/backend/src/services/identity_service.rs) · [ReplayGuard persistence and recovery](architecture.md)

A person or organization owns the chrono-cd application. GitHub Actions uses a separate expiring Agent Key, stored as `CHRONO_CD_API_KEY` in the GitHub `production` environment. Its scope lets Actions read one app and its status and update its images. Refresh the scope from the live spec after first creation and after spec changes. To rotate, replace the secret with a new scoped key, verify a deployment and revoke the old key. The OAuth client ID, Assistant Agent Key ID, service connection ID and deployment owner ID each identify a different object. [Deploy your app](../infra/chrono-cd/README.md) · [Scope and rotate the deployment key](../infra/chrono-cd/credentials.md)

</details>

[简体中文](identity.zh.md) · [Template quick start](../README.md)
