#!/bin/sh
set -eu
KUBECONFIG=mock
LAB_STATE=mock
. infra/local/lab/storage/common.sh

kubectl() {
    case "$*" in
        "exec redis-0 -c redis -- redis-cli -e --raw -p 26379 SENTINEL GET-MASTER-ADDR-BY-NAME lab")
            printf '%s\n%s\n' "$host" "$port" ;;
        "exec -i redis-0 -c redis -- redis-cli -e --raw -h redis")
            read -r claim
            read -r wait_for_aof
            [ "$claim" = 'SET lab:claim:abcd original NX EX 300' ] || return 90
            [ "$wait_for_aof" = 'WAITAOF 1 1 2000' ] || return 91
            printf 'OK\n%s\n%s\n' "$primary" "$followers" ;;
        "exec redis-0 -c redis -- redis-cli -e --raw -h redis SET lab:claim:abcd duplicate NX EX 300")
            printf '%s\n' "$duplicate_reply" ;;
        "exec redis-0 -c redis -- redis-cli -e --raw -h redis GET lab:claim:abcd")
            printf '%s\n' "$stored" ;;
        *) printf 'unexpected argv: %s\n' "$*" >&2; return 99 ;;
    esac
    return "$status"
}

status=0
port=6379
host=redis-2.redis-nodes.l4h-lab.svc.cluster.local
[ "$(redis_writer)" = redis-2 ]
host=redis-3.redis-nodes.l4h-lab.svc.cluster.local
if redis_writer 2>/dev/null; then exit 1; fi
host=redis-0.redis-nodes.l4h-lab.svc.cluster.local
port=26379
if redis_writer 2>/dev/null; then exit 1; fi
port=6379
primary=1
followers=2
confirm_claim lab:claim:abcd >/dev/null
primary=0
if confirm_claim lab:claim:abcd >/dev/null; then exit 1; fi
primary=1
followers=1
confirm_claim lab:claim:abcd >/dev/null
followers=0
if confirm_claim lab:claim:abcd >/dev/null; then exit 1; fi
followers=2
duplicate_reply=
stored=original
reject_replay lab:claim:abcd >/dev/null
stored=duplicate
if reject_replay lab:claim:abcd >/dev/null; then exit 1; fi
stored=original
duplicate_reply=OK
if reject_replay lab:claim:abcd >/dev/null; then exit 1; fi
duplicate_reply=
status=124
for operation in redis_writer confirm_claim reject_replay; do
    code=0
    "$operation" lab:claim:abcd >/dev/null || code=$?
    [ "$code" -eq 124 ]
done
printf 'Storage command boundary checks passed.\n'

# Record side effects from the real startup script, including command substitutions.
check_mongo_start() (
    scenario=$1
    expected=$2
    actions=$3
    direct='mongodb://127.0.0.1:27017/?directConnection=true'
    shell="exec mongo-0 -- mongosh --quiet --norc --json=relaxed"
    admin="--eval db.getSiblingDB('admin').runCommand"
    kubectl() {
        case "$*" in
            'get statefulset/mongo pvc/data-mongo-0 pvc/data-mongo-1 pvc/data-mongo-2 configmap/lab-root --ignore-not-found -o name')
                printf 'inventory' >&3
                case "$scenario" in
                    inventory-timeout) return 124 ;;
                    claim-*) printf 'persistentvolumeclaim/data-mongo-%s\n' "${scenario#claim-}" ;;
                    old-identity) printf 'configmap/lab-root\n' ;;
                    reuse|lost-config|reconfig-*) printf 'statefulset.apps/mongo\n' ;;
                esac ;;
            'apply -f infra/local/lab/storage/mongo.yaml -f infra/local/lab/storage/redis.yaml')
                printf ' apply' >&3 ;;
            'rollout status statefulset/mongo --timeout=300s') : ;;
            "$shell $direct $admin"'({"hello":1})')
                case "$scenario" in
                    malformed) printf 'invalid\n' ;;
                    hello-timeout) printf 'fresh\n'; return 124 ;;
                    *) printf 'fresh\n' ;;
                esac ;;
            "$shell $direct $admin"'({"replSetInitiate":{"_id":"lab","members":['*)
                printf ' init' >&3
                if [ "$scenario" = init-timeout ]; then return 124; fi
                printf 'initialized\n' ;;
            "$shell $mongo_uri $admin"'({"hello":1})')
                case "$scenario" in
                    fresh|reuse|reconfig-*) printf 'primary\n' ;;
                    *) printf 'primary\n'; return 42 ;;
                esac ;;
            "$shell $mongo_uri $admin"'({"replSetGetConfig":1})')
                IFS= read -r reply <&4 || return 99
                printf ' read' >&3
                case "$reply:$scenario" in
                    before:reconfig-initial-timeout) printf 'before\n'; return 124 ;;
                    after:reconfig-empty) return 42 ;;
                    after:reconfig-no-reply) return 0 ;;
                    after:reconfig-timeout) printf 'after\n'; return 124 ;;
                    *) printf '%s\n' "$reply" ;;
                esac ;;
            "$shell $mongo_uri $admin"'(EJSON.deserialize(update))')
                printf ' reconfig' >&3
                if [ "$scenario" = reconfig-no-ack ]; then return 0; fi
                printf 'updated\n'
                if [ "$scenario" = reconfig-write-timeout ]; then return 124; fi ;;
            'rollout status statefulset/redis --timeout=300s') printf ' redis' >&3 ;;
            'rollout status deployment/redis-router --timeout=180s') : ;;
            'exec redis-0 -c redis -- redis-cli -e --raw -p 26379 SENTINEL GET-MASTER-ADDR-BY-NAME lab')
                printf '%s\n6379\n' "$host" ;;
            'exec redis-0 -c redis -- redis-cli -e --raw -h redis PING') printf 'PONG\n' ;;
            *) printf 'Unexpected kubectl arguments: %s\n' "$*" >&2; return 99 ;;
        esac
    }
    jq() {
        IFS= read -r response || return 99
        case "$1:$response" in
            -e:fresh|-e:initialized) return 0 ;;
            -e:invalid) return 1 ;;
            -er:primary) printf 'mongo-1.mongo:27017\n' ;;
            -ecs:before|-ecs:after|-ecs:)
                [ "$#" = 5 ] && [ "$2" = --argjson ] && [ "$3" = timing ] && [ "$4" = "$timing" ] || return 99
                case "$response:$scenario" in
                    :*) return 4 ;;
                    before:reconfig-*|after:reconfig-stale) printf 'update\n' ;;
                    *) printf '"configured"\n' ;;
                esac ;;
            -es:updated) return 0 ;;
            -es:) return 1 ;;
            *) return 99 ;;
        esac
    }
    # up.sh enables errexit. Keep the assignment out of an if/|| context.
    set +e
    # The two reads use the same command in distinct subshells.
    actual=$( { . infra/local/lab/storage/up.sh; } 3>&1 >/dev/null 2>&1 4<<EOF
before
after
EOF
    )
    result=$?
    set -e
    if [ "$result" != "$expected" ] || [ "$actual" != "$actions" ]; then
        printf 'MongoDB %s: exit %s, observed %s\n' "$scenario" "$result" "$actual" >&2
        exit 1
    fi
)
for mode in claim-0 claim-1 claim-2 old-identity lost-config; do
    check_mongo_start "$mode" 42 'inventory apply'
done
check_mongo_start reuse 0 'inventory apply read redis'
check_mongo_start inventory-timeout 124 'inventory'
check_mongo_start hello-timeout 124 'inventory apply'
check_mongo_start malformed 2 'inventory apply'
check_mongo_start fresh 0 'inventory apply init read redis'
check_mongo_start init-timeout 124 'inventory apply init'
check_mongo_start reconfig-ok 0 'inventory apply read reconfig read redis'
check_mongo_start reconfig-initial-timeout 124 'inventory apply read'
check_mongo_start reconfig-timeout 124 'inventory apply read reconfig read'
check_mongo_start reconfig-empty 42 'inventory apply read reconfig read'
check_mongo_start reconfig-no-reply 4 'inventory apply read reconfig read'
check_mongo_start reconfig-stale 1 'inventory apply read reconfig read'
check_mongo_start reconfig-no-ack 1 'inventory apply read reconfig'
check_mongo_start reconfig-write-timeout 124 'inventory apply read reconfig'
printf 'MongoDB startup: retained volumes, fresh initialization, reconfiguration and readback failures verified.\n'
