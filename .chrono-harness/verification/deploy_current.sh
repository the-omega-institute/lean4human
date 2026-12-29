#!/bin/sh
# Exercise the production gate in a subshell. All release commands are shell mocks.
set -eu
# Stop at the first tool setup action. Only initial integration pushes need
# a comparison against the default branch when GitHub supplies a zero before.
(
    GITHUB_ACTIONS=true GITHUB_JOB=select GITHUB_EVENT_PATH=event.json
    mise() { exit 90; }
    mkdir() { [ "$*" = '-p .chrono-harness/bin' ] || exit 91; exit 47; }
    jq() {
        [ "$*" = '-e .before | test("^0+$") event.json' ] || exit 92
        [ "$zero" = true ]
    }
    check_setup() {
        GITHUB_REF=refs/heads/$1 GITHUB_EVENT_NAME=$2 zero=$3
        result=0
        (set --; . .chrono-harness/ci/bootstrap.sh) || result=$?
        [ "$result" = "$4" ] || { echo "setup $* returned $result" >&2; exit 1; }
    }
    check_setup dev push true 0
    check_setup dev push false 47
    check_setup integration/team/one push true 47
    check_setup integration/site push false 47
    check_setup integration/site workflow_dispatch true 0
    check_setup feature/site pull_request true 47
)
root=$PWD
tmp=$(command mktemp -d "${TMPDIR:-/tmp}/deploy-current.XXXXXXXX")
tmp=$(cd "$tmp" && pwd)
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/B" "$tmp/C"
GITHUB_OUTPUT=$tmp/output GITHUB_STEP_SUMMARY=$tmp/summary RUNNER_TEMP=$tmp
GITHUB_SHA=A GITHUB_REF_NAME=dev GITHUB_ENV=$tmp/env GITHUB_PATH=$tmp/path

git() {
    case "$*" in
        'fetch --no-tags origin refs/heads/dev') ;;
        'rev-parse FETCH_HEAD') echo "$tip" ;;
        "merge-base --is-ancestor A $tip") return "$ancestry" ;;
        'rev-list --first-parent A..C') printf 'C\nB\n' ;;
        'rev-parse C^1') echo B ;;
        'rev-parse B^1') echo A ;;
        "worktree add --detach $tmp/B B"|"worktree add --detach $tmp/C C") ;;
        "worktree remove $tmp/B"|"worktree remove $tmp/C") echo "remove ${3##*/}" >> "$tmp/events" ;;
        *) echo "unexpected git $*" >&2; exit 99 ;;
    esac
}
mktemp() { echo "$tmp/$revision"; }
sh() {
    [ "$*" = .chrono-harness/ci/bootstrap.sh ] || exit 95
    [ "$PWD" != "$root" ] || { echo 'bootstrap ran in release checkout' >&2; exit 96; }
    [ "$GITHUB_ENV,$GITHUB_PATH,$GITHUB_OUTPUT" = /dev/null,/dev/null,/dev/null ] || exit 97
    echo "prepare ${PWD##*/}" >> "$tmp/events"
    [ "$fault" != bootstrap ] || return 3
    echo 'install log'
}
bash() {
    case "$PWD $*" in
        "$tmp/C .chrono-harness/ci/app-jobs.sh B C"|"$tmp/B .chrono-harness/ci/app-jobs.sh A B") ;;
        *) echo 'selector and revision differ' >&2; exit 4 ;;
    esac
    echo "select $2 $3" >> "$tmp/events"
    [ "$fault" != selector ] || return 4
    if [ "$3" = "$release" ]; then echo release; else echo checks; fi
}
jq() {
    read -r selection
    [ "$fault" != malformed ] || return 5
    case "$selection" in release) echo true ;; checks) echo false ;; *) exit 98 ;; esac
}
run_case() {
    tip=$1 ancestry=$2 release=$3 fault=$4
    : > "$tmp/events"; : > "$tmp/output"; : > "$tmp/summary"
    set +e
    (set -eu; . .chrono-harness/ci/deploy-current.sh)
    status=$?
    set -e
    [ "$status" = "$5" ] && [ "$(cat "$tmp/output")" = "$6" ] &&
        [ "$(cat "$tmp/events")" = "$7" ] || {
        echo "failed $*, got exit $status" >&2
        cat "$tmp/output" "$tmp/events" >&2
        exit 1
    }
    if [ "$5" = 0 ] && [ -z "$6" ]; then [ -s "$tmp/summary" ]; fi
}
latest='prepare C
select B C
remove C'
both="$latest
prepare B
select A B
remove B"
run_case C 0 - - 0 deploy=true "$both"
run_case C 0 C - 0 '' "$latest"
run_case C 0 B - 0 '' "$both"
run_case A 0 - - 0 deploy=true ''
run_case C 1 - - 0 '' ''
run_case C 128 - - 128 '' ''
run_case C 0 - bootstrap 3 '' 'prepare C
remove C'
run_case C 0 - selector 4 '' "$latest"
run_case C 0 - malformed 5 '' "$latest"
