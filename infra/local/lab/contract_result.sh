#!/bin/sh
api_test() {
    rustup run --install 1.97.0 cargo test --locked --manifest-path api/Cargo.toml \
        --target-dir .chrono-harness/state/api/cargo "$@"
}

# libtest may interleave tracing with the progress line. Pair each successes
# footer with its own summary, allowing other binaries to have zero matches.
contract_result() (
    [ "$1" -eq 0 ] || return "$1"
    matched=0 named=0 footer=0
    while IFS= read -r line; do
        case "$line" in
            'successes:') footer=1 ;;
            "    $2")
                [ "$footer" = 1 ] && [ "$named" = 0 ] || return 1
                named=1 ;;
            'test result: ok. 1 passed; 0 failed; 0 ignored;'*)
                [ "$named" = 1 ] && [ "$matched" = 0 ] || return 1
                matched=1 named=0 footer=0
                printf '%s\n' "$2" "$line" ;;
            'test result: ok. 0 passed; 0 failed; 0 ignored;'*)
                [ "$named" = 0 ] || return 1
                footer=0 ;;
            'test result:'*) return 1 ;;
            '15001 fresh '*|'research actors: '*) printf '%s\n' "$line" ;;
        esac
    done
    [ "$matched" = 1 ] && [ "$named" = 0 ]
)

run_contract() {
    api_test "$1" -- --ignored --exact --test-threads=1 --show-output
}
