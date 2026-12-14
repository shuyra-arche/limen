#!/usr/bin/env bash
# Check all target-specific normal and build edges, even on a Host runner.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
for manifest in Cargo.toml verify/Cargo.toml; do
    cargo metadata --locked --format-version 1 --manifest-path "$manifest" |
        jq -e --arg manifest "$manifest" '
            def package($name):
                [.packages[] | select(.name == $name)] |
                if length == 1 then .[0]
                else error("expected one instance of " + $name) end;
            def dependencies($name):
                package($name) | [.dependencies[] | select(.kind != "dev") | .name] | sort;
            def require_edges($name; $expected):
                dependencies($name) as $actual |
                if $actual == ($expected | sort) then true
                else error($name + " production dependencies " + ($actual | tostring)) end;
            require_edges("metal"; [])
            and require_edges("limen-treaty"; [])
            and ($manifest != "Cargo.toml" or require_edges("limen-client"; ["limen-treaty"]))
            and require_edges("limen-server"; ["limen-treaty", "metal"])
            and require_edges("metal-riscv64"; ["metal"])
            and require_edges("metal-aarch64"; ["metal"])
            and require_edges("metal-x86-64"; ["metal"])
            and require_edges("metal-platform"; ["metal", "metal-aarch64", "metal-riscv64", "metal-x86-64", "uefi"])
            and ($manifest == "Cargo.toml" or require_edges("guest-kernel"; ["limen-treaty", "metal"]))
        ' >/dev/null
done

# Test the resolved graph for each image selection, including transitive
# dependencies of the shared UEFI fixture. Host model tests remain unrestricted.
check_guest_backend() {
    local arch=$1 target=$2 expected=$3 actual
    actual=$(cargo tree --locked --manifest-path verify/Cargo.toml \
        -p kernel-guest -p "$arch-guest" -p module-guest --target "$target" \
        --prefix none --format '{p}' |
        awk '$1 ~ /^metal-(riscv64|aarch64|x86-64)$/ { print $1 }' | sort -u)
    if [[ "$actual" != "$expected" ]]; then
        printf 'Unexpected Metal backends for %s: %s (expected %s)\n' "$target" "$actual" "$expected" >&2
        return 1
    fi
}
check_guest_backend riscv64 riscv64gc-unknown-none-elf metal-riscv64
check_guest_backend aarch64 aarch64-unknown-uefi metal-aarch64
check_guest_backend x86_64 x86_64-unknown-uefi metal-x86-64
