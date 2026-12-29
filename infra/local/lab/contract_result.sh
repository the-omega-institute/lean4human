#!/bin/sh
api_test() {
    rustup run --install 1.97.0 cargo test --locked --manifest-path api/Cargo.toml \
        --target-dir .chrono-harness/state/api/cargo "$@"
}

# With --show-output, libtest can print two successes: sections. The first
# holds captured logs. Only the last, single-name list identifies the winner.
contract_result() (
    [ "$1" -eq 0 ] || return "$1"
    matched=0 footer=none
    while IFS= read -r line; do
        case "$line" in
            'successes:') footer=list ;;
            'test result: ok. 1 passed; 0 failed; 0 ignored;'*)
                [ "$footer" = exact ] && [ "$matched" = 0 ] || return 1
                matched=1 footer=none
                printf '%s\n' "$2" "$line" ;;
            'test result: ok. 0 passed; 0 failed; 0 ignored;'*)
                [ "$footer" = none ] || return 1 ;;
            'test result:'*) return 1 ;;
            *)
                case "$footer:$line" in
                    "list:    $2") footer=exact ;;
                    exact:) ;;
                    exact:*) return 1 ;;
                    *) footer=none ;;
                esac
                case "$line" in
                    '15001 fresh '*|'research actors: '*) printf '%s\n' "$line" ;;
                esac ;;
        esac
    done
    [ "$matched" = 1 ] && [ "$footer" = none ]
)

run_contract() {
    api_test "$1" -- --ignored --exact --test-threads=1 --show-output
}
