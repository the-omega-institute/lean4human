#!/bin/sh
set -eu
. infra/local/lab/storage/common.sh
storage=infra/local/lab/storage
mongo_direct='mongodb://127.0.0.1:27017/?directConnection=true'

# Record prior state before apply creates the StatefulSet and claims. An
# unconfigured listener alone cannot distinguish a new lab from a damaged one.
prior=$(kubectl get statefulset/mongo pvc/data-mongo-0 pvc/data-mongo-1 pvc/data-mongo-2 \
    configmap/lab-root --ignore-not-found -o name)
kubectl apply -f "$storage/mongo.yaml" -f "$storage/redis.yaml"
kubectl rollout status statefulset/mongo --timeout=300s
if [ -z "$prior" ]; then
    hello=$(mongo_command "$mongo_direct" admin '{"hello":1}')
    printf '%s\n' "$hello" | jq -e '.ok == 1 and .isreplicaset == true and .setName == null' >/dev/null || {
        echo 'Cannot confirm a new MongoDB replica set. Preserve the lab volumes.' >&2
        exit 2
    }
    init=$(mongo_command "$mongo_direct" admin '{"replSetInitiate":{"_id":"lab","members":[
        {"_id":0,"host":"mongo-0.mongo:27017"},
        {"_id":1,"host":"mongo-1.mongo:27017"},
        {"_id":2,"host":"mongo-2.mongo:27017"}]}}')
    printf '%s\n' "$init" | jq -e '.ok == 1'
fi
primary=$(mongo_primary) || {
    rc=$?
    echo 'No verified MongoDB primary. Preserve the lab volumes and recover the original replica set.' >&2
    exit "$rc"
}
printf 'MongoDB primary %s\n' "$primary"
# Detect the missing peer early on this single-host network. Preserve catch-up
# and majority writes, and leave the application's selection deadline alone.
timing='{"electionTimeoutMillis":1500,"heartbeatIntervalMillis":250,"heartbeatTimeoutSecs":1}'
mongo_timing_update() {
    # kubectl can fail after emitting a complete reply. Check its status first.
    config=$(mongo_command "$mongo_uri" admin '{"replSetGetConfig":1}') || return
    printf '%s\n' "$config" | jq -ecs --argjson timing "$timing" '
        select(length == 1) | .[0] |
        select(.ok==1 and .config._id=="lab") | .config |
        select([.members[].host]|sort==["mongo-0.mongo:27017","mongo-1.mongo:27017","mongo-2.mongo:27017"]) |
        if .settings | contains($timing)
        then "configured"
        else .version+=1 | .settings+=$timing |
            {replSetReconfig:.,maxTimeMS:20000} end'
}
update=$(mongo_timing_update)
if [ "$update" != '"configured"' ]; then
    confirmed=$(mongo_command "$mongo_uri" admin "EJSON.deserialize($update)") || {
        rc=$?
        printf '%s\n' "$confirmed" >&2
        exit "$rc"
    }
    printf '%s\n' "$confirmed" | jq -es 'length == 1 and .[0].ok == 1'
    update=$(mongo_timing_update)
    if [ "$update" != '"configured"' ]; then
        echo 'MongoDB replica set timing did not take effect.' >&2
        exit 1
    fi
fi
kubectl rollout status statefulset/redis --timeout=300s
kubectl rollout status deployment/redis-router --timeout=180s
writer=$(redis_writer)
printf 'Redis primary %s\n' "$writer"
ping=$(redis_cmd redis PING)
[ "$ping" = PONG ]
