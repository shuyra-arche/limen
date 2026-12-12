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
            and require_edges("metal-platform"; ["metal-aarch64", "metal-riscv64", "metal-x86-64", "uefi"])
            and ($manifest == "Cargo.toml" or require_edges("guest-kernel"; ["limen-treaty", "metal"]))
        ' >/dev/null
done
