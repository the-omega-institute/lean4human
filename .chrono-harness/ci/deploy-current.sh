#!/bin/sh
set -eu

git fetch --no-tags origin "refs/heads/$GITHUB_REF_NAME"
tip=$(git rev-parse FETCH_HEAD)
git merge-base --is-ancestor "$GITHUB_SHA" "$tip" || {
    status=$?
    [ "$status" = 1 ] || exit "$status"
    echo 'Deployment skipped. The candidate is outside the current release branch history.' >> "$GITHUB_STEP_SUMMARY"
    exit 0
}

# Judge each protected release branch revision with its own checkout and tools.
# Keep the release checkout and the rollout step's Actions files unchanged.
select_revision() {
    set -e
    cd "$tree"
    export GITHUB_WORKSPACE="$PWD" GITHUB_ENV=/dev/null GITHUB_PATH=/dev/null
    export GITHUB_OUTPUT=/dev/null GITHUB_STEP_SUMMARY=/dev/null GITHUB_STATE=/dev/null
    sh .chrono-harness/ci/bootstrap.sh >&2
    bash .chrono-harness/ci/app-jobs.sh "$base" "$revision"
}

if [ "$tip" != "$GITHUB_SHA" ]; then
    later=$(git rev-list --first-parent "$GITHUB_SHA..$tip")
    for revision in $later; do
        base=$(git rev-parse "$revision^1")
        tree=$(mktemp -d "$RUNNER_TEMP/deploy-current.XXXXXXXX")
        git worktree add --detach "$tree" "$revision"
        trap 'git worktree remove "$tree"' EXIT
        selected=$(select_revision)
        trap - EXIT
        git worktree remove "$tree"
        superseded=$(printf '%s\n' "$selected" | jq -ers '
            if length == 1 and (.[0] | all(.web, .api, .spec; type == "boolean"))
            then .[0] | (.web or .api or .spec) | tostring
            else error("invalid release selection") end')
        if [ "$superseded" = true ]; then
            echo 'Deployment skipped. A later release branch commit changed release inputs.' >> "$GITHUB_STEP_SUMMARY"
            exit 0
        fi
    done
fi
echo 'deploy=true' >> "$GITHUB_OUTPUT"
