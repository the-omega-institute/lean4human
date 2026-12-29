#!/bin/sh
set -eu

# Integration creation also compares revisions, using the repository default.
if [ "${GITHUB_ACTIONS:-}" = true ] && [ "${GITHUB_JOB:-}" = select ]; then
    case "${GITHUB_EVENT_NAME:-}" in
        workflow_dispatch) exit 0 ;;
        push)
            case "${GITHUB_REF:?missing push ref}" in
                refs/heads/integration/?*) ;;
                *)
                    if jq -e '.before | test("^0+$")' "${GITHUB_EVENT_PATH:?missing push payload}" >/dev/null; then
                        exit 0
                    fi ;;
            esac ;;
    esac
fi

# The generated workflow runs on ubuntu-24.04. Local setup already provides mise.
if ! command -v mise >/dev/null 2>&1; then
    : "${RUNNER_TEMP:?install mise to use the checks locally}"
    manager_dir=$(mktemp -d "$RUNNER_TEMP/template-mise.XXXXXXXX")
    curl --fail --silent --show-error --location \
        https://github.com/jdx/mise/releases/download/v2026.11.12/mise-v2026.11.12-linux-x64 \
        --output "$manager_dir/mise"
    (cd "$manager_dir" && printf '%s  mise\n' \
        9c12c24f5eac6b6357e5265e2629166cc3005459037f5d747680a99e375ff2ab | sha256sum -c -)
    chmod 700 "$manager_dir/mise"
    export PATH="$manager_dir:$PATH"
    printf '%s\n' "$manager_dir" >> "${GITHUB_PATH:?missing Actions path file}"
fi

bin=.chrono-harness/bin
mkdir -p "$bin"
programs=$(jq -er '.tools[].program | select(startswith(".chrono-harness/bin/"))' .chrono-harness/config.json)
if [ "$#" -eq 0 ] && [ "${GITHUB_ACTIONS:-}" = true ]; then
    case "${GITHUB_JOB:?missing check job}" in
        select|deploy)
            # app-jobs.sh uses filemap, its revision binder, registration and classification.
            set -- http:chrono-judge-filemap http:chrono-harness http:chrono-judge-registration http:chrono-judge-mixed
            ;;
        check)
            # The file judge consumes the CI tools, diagnostic publisher and project proof toolchain.
            set -- http:chrono-harness http:chrono-ci http:chrono-judge-ci http:chrono-judge-filemap \
                http:chrono-judge-registration http:chrono-judge-mixed http:chrono-judge-projects \
                http:chrono-judge-routes http:chrono-diagnostics http:verus
            ;;
        *) echo "Unregistered check job: $GITHUB_JOB" >&2; exit 2 ;;
    esac
    programs=$(printf '%s\n' "$@" | sed "s|^http:|$bin/|")
    if [ "$GITHUB_JOB" = check ]; then set -- "$@" rust; fi
    mise trust
    mise install "$@"
fi
while IFS= read -r program; do
    case "${program#"$bin"/}" in */*|""|.|..) echo "Invalid tool path: $program" >&2; exit 1 ;; esac
    name=${program##*/}
    if [ "${1:-}" = --installed ]; then
        selected=$(mise ls --current --json "http:$name")
        if [ "$(printf '%s\n' "$selected" | jq -er 'length')" = 0 ]; then continue; fi
    fi
    installed=$(mise which "$name")
    if [ -e "$program" ] && [ ! -L "$program" ]; then
        echo "A file already occupies the registered tool path: $program" >&2
        exit 1
    fi
    ln -sfn "$installed" "$program"
done <<EOF
$programs
EOF
if [ -n "${GITHUB_PATH:-}" ]; then
    if [ "${GITHUB_ACTIONS:-}" = true ]; then
        printf '%s\n' "$PWD/$bin" >> "$GITHUB_PATH"
    else
        mise bin-paths >> "$GITHUB_PATH"
    fi
fi
