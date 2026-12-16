# Configure the production deployment credential

**English** · [简体中文](credentials.zh.md)

Use your signed-in NyxID account to create an expiring Agent Key. Restrict it to reading one app, reading its status and updating its images. NyxID checks the project, app, query parameters and `PUT` request body. The Web and API image fields accept strings with a length limit. When a private stats worker is linked, its image is also writable. All other worker fields stay pinned. Actions constructs the references from your repository's package names and the build digests. Holders of this key can replace the code of each managed service. [NyxID operation scopes](https://github.com/ChronoAIProject/NyxID/blob/34d0fed24694e82b33c22e73a63527e1b6b59d06/docs/AGENT_OPERATION_SCOPES.md)

## Select the target

Use a NyxID CLI that supports `api-key operations --inputs`, GitHub CLI, jq, Node and Bash. At your repository root, replace the example values with your repository, project and application. For an organization, set its UUID. The script saves the secret in this repository's GitHub `production` environment.

```bash
export GITHUB_REPOSITORY=your-org/your-repo
export CD_PROJECT=apps CD_APP=my-app
export CD_ORG=''  # organization UUID for an organization app
```

For an existing app, the commands below read its current configuration. If the app has not been created yet, download the creation manifest from a manual release and set `CREATE_SPEC` to the local path to its `app.json`. After creation the platform fills in defaults. Refresh the scopes from the live app spec. Refresh them again when you change environment variables, resources or the service list. [First deployment and artifacts](README.md)

## Create, restrict and store the key

Sign in to both NyxID and GitHub in the same Bash session. The secret value stays in the process and the standard input to GitHub. Keep the printed key ID for scope refresh and rotation.

```bash
(
  set +x
  set -euo pipefail
  umask 077
  temp=$(mktemp -d)
  trap 'rm -f -- "$temp/app" "$temp/operations" "$temp/inputs" "$temp/saved"; rmdir -- "$temp"' EXIT

  cd_path="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
  org_args=()
  if [[ -n "$CD_ORG" ]]; then
    org_args=(--org "$CD_ORG")
    cd_path+="?org_id=$CD_ORG"
  fi
  if [[ -n "${CREATE_SPEC:-}" ]]; then
    cp "$CREATE_SPEC" "$temp/app"
  else
    nyxid proxy request chrono-cd "$cd_path" --output json > "$temp/app"
  fi
  # Set KEY_ID when refreshing the permissions of an existing key.
  if [[ -z "${KEY_ID:-}" ]]; then
    created=$(nyxid api-key create --terminal --name "$CD_APP-actions" \
      --scopes proxy --allowed-services chrono-cd --expires-in-days 90 "${org_args[@]}" --output json)
    KEY_ID=$(jq -er '.id' <<< "$created")
    echo "Deployment key ID $KEY_ID"
    jq -e '.full_key | type == "string" and length > 0' <<< "$created" >/dev/null
  fi

  nyxid api-key operations "$KEY_ID" --output json > "$temp/operations"
  cargo +1.97.0 run --quiet --locked --manifest-path infra/chrono-cd/Cargo.toml -- scope "$temp/app" "$temp/operations" > "$temp/inputs"
  selected=()
  while IFS= read -r endpoint; do selected+=(--allow-endpoint "$endpoint"); done < <(jq -r 'keys[]' "$temp/inputs")
  nyxid api-key operations "$KEY_ID" --service chrono-cd "${selected[@]}" \
    --inputs "$temp/inputs" --output json > /dev/null
  nyxid api-key operations "$KEY_ID" --output json > "$temp/saved"
  jq -e --slurpfile expected "$temp/inputs" '
    length == 1 and (.[0] | .service_slug == "chrono-cd" and .all_operations == false
      and (.endpoint_ids | sort) == ($expected[0] | keys) and .inputs == $expected[0]
      and ((.rules // []) | length) == 0)' "$temp/saved" > /dev/null

  if [[ -n "${created:-}" ]]; then
    jq -ej '.full_key | select(type == "string" and length > 0)' <<< "$created" |
      gh secret set CHRONO_CD_API_KEY --env production --repo "$GITHUB_REPOSITORY"
  fi
)
```

If setting the scope fails after key creation, the CLI reports the error and key ID. Revoke the unused key with `nyxid api-key delete "$KEY_ID" --yes`, then resolve the error. After the first deployment from a creation manifest, run `unset CREATE_SPEC`, set `KEY_ID` to the printed identifier and run the script again against the live app. To rotate the credential, replace the GitHub secret with a new scoped key, verify a deployment and revoke the old key.

## Unattended approval policy

Run `nyxid approval service-configs --output json` to inspect your personal policy. For an organization add `--org "$CD_ORG"`. If the policy already allows the two reads and the update for that app, it is ready to use. If an update requires confirmation, the owner can add an `auto_allow` rule for method `PUT` and the exact resource path `/api/v1/projects/<project>/apps/<app>`. If reads require confirmation, add rules for the exact app and status `GET` paths as well. Rules match in order. Preserve existing rules and defaults, and check the organization's mandatory approval requirements. `nyxid approval set-config --rule` replaces the full rule list, so include the existing entries when updating a shared policy. [NyxID approval CLI](https://github.com/ChronoAIProject/NyxID/blob/34d0fed24694e82b33c22e73a63527e1b6b59d06/cli/src/commands/approval.rs)
