#!/bin/sh
set -eu
. infra/local/lab/images.sh
actual=1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef
check_digest "sha256:$actual"
for invalid in "" "sha256:" "$actual" "sha256:${actual}0" "sha256:${actual%?}" "sha256:z${actual%?}"; do
    if check_digest "$invalid"; then exit 1; fi
done
git() {
    case "$*" in
        "diff --quiet old new -- .dockerignore api/Dockerfile api/Cargo.toml api/Cargo.lock api/config/app.toml api/src app.config.json locales.json web docs")
            return "$status" ;;
        *) return 99 ;;
    esac
}
for status in 0 1 128; do
    code=0
    same_sources old new || code=$?
    [ "$code" = "$status" ]
done
printf 'Image input checks passed.\n'
. infra/local/lab/node.sh
DOCKER_HOST=unix://$HOME/.colima/l4h-lab/docker.sock
node=k3d-l4h-lab-agent-0
label=l4h-lab
restarted=no
kubectl() {
    case "$*" in
        "get node $node -o jsonpath={.metadata.labels.lab-role}") printf worker ;;
        "wait --for=condition=Ready node/$node --timeout=90s") return 0 ;;
        *) return 99 ;;
    esac
}
docker() {
    case "$*" in
        "inspect -f {{.Id}} {{.State.Running}} {{index .Config.Labels \"k3d.cluster\"}} {{index .Config.Labels \"k3d.role\"}} $node")
            printf '%s true %s agent' "$actual" "$label" ;;
        "inspect -f {{.State.StartedAt}} $actual") printf '%s' "$restarted" ;;
        "restart --timeout 10 $actual") restarted=yes; return "$status" ;;
        *) return 99 ;;
    esac
}
if restart_worker k3d-l4h-lab-server-0; then exit 1; fi
label=other
if restart_worker "$node"; then exit 1; fi
[ "$restarted" = no ]
label=l4h-lab
status=124
code=0
restart_worker "$node" >/dev/null || code=$?
[ "$code" = 124 ]
restarted=no
status=0
restart_worker "$node" >/dev/null
[ "$restarted" = yes ]
printf 'Worker ownership checks passed.\n'

# The same filter is sent to multiple binaries. Only one may supply the result.
. infra/local/lab/contract_result.sh
name=auth::tests::redis_proxy_validates_signature_claims_and_single_use
zero='test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out'
one='test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out'
rustup() {
    [ "$*" = "run --install 1.97.0 cargo test --locked --manifest-path api/Cargo.toml --target-dir .chrono-harness/state/api/cargo $name -- --ignored --exact --test-threads=1 --show-output" ] || return 99
    printf '%s\n' "$zero" 'successes:' "$names" '' "$summary" "$extra"
    return "$cargo_status"
}
for scenario in pass empty wrong duplicate-name duplicate-result split ignored failed nonzero timeout \
    logged-name logged-name-wrong-footer logged-name-no-footer extra-winner; do
    names="    $name" summary=$one extra=$zero cargo_status=0 expected=1
    case "$scenario" in
        pass) expected=0 ;;
        empty) names= summary=$zero ;;
        wrong) names="${names}_other" ;;
        duplicate-name) names="$names
$names" ;;
        duplicate-result) extra=$one ;;
        split) summary=$zero extra=$one ;;
        logged-name|logged-name-wrong-footer|logged-name-no-footer)
            winner=$name
            if [ "$scenario" = logged-name ]; then expected=0; else winner=another_case; fi
            names="
---- $winner stdout ----
    $name"
            if [ "$scenario" != logged-name-no-footer ]; then
                names="$names

successes:
    $winner"
            fi ;;
        extra-winner) names="$names
    another_case" ;;
        ignored) summary='test result: ok. 1 passed; 0 failed; 1 ignored;' ;;
        failed) extra='test result: FAILED. 0 passed; 1 failed; 0 ignored;' ;;
        nonzero) cargo_status=101 expected=101 ;;
        timeout) cargo_status=124 expected=124 ;;
    esac
    rc=0
    log=$(run_contract "$name") || rc=$?
    result=0
    contract_result "$rc" "$name" >/dev/null <<EOF || result=$?
$log
EOF
    [ "$result" = "$expected" ] || { echo "$scenario: expected $expected, got $result" >&2; exit 1; }
done
echo 'Exact contract names, counts and exit codes verified.'
