#!/usr/bin/env bash
# One-time review of matched linked production Server Images. This does not
# execute these extra builds or replace the ordinary Target receipts.
set -euo pipefail
baseline=$(cd "${1:?baseline checkout required}" && pwd)
candidate=$(cd "${2:?candidate checkout required}" && pwd)
target=${3:?target required}
profile=${4:?profile required}
mkdir -p "${5:?evidence directory required}"
evidence=$(cd "$5" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
case "$profile" in
    debug) profile_args=() ;;
    release) profile_args=(--release) ;;
    *) exit 2 ;;
esac
case "$target" in
    riscv64gc-unknown-none-elf)
        package=processor-server-guest
        extension=elf
        ;;
    aarch64-unknown-uefi|x86_64-unknown-uefi)
        package=processor-uefi-guest
        extension=efi
        ;;
    *) exit 2 ;;
esac

build() {
    local label=$1 root=$2 expected=$3 map_arg
    local output="$evidence/$label"
    mkdir -p "$output"
    (
        cd "$root"
        git rev-parse HEAD >"$output/source.txt"
        [[ $(cat "$output/source.txt") == "$expected" ]]
        rustc -Vv >"$output/rustc.txt"
        cargo -V >"$output/cargo.txt"
        if [[ "$extension" == elf ]]; then
            map_arg="-Clink-arg=-Map=$output/image.map"
        else
            map_arg="-Clink-arg=/map:$output/image.map"
        fi
        # Same actual package, target, profile, linker scripts and provider
        # choice as the native Runner; only request a linker map additionally.
        cargo rustc --locked --manifest-path verify/Cargo.toml \
            -p "$package" --bin "$package" --target "$target" \
            --target-dir "$scratch/$label" "${profile_args[@]}" \
            --message-format=json -- "$map_arg" \
            >"$output/build.jsonl" 2>"$output/build.log" ||
            { cat "$output/build.log" >&2; cat "$output/build.jsonl" >&2; exit 1; }
        executable=$(jq -ser --arg package "$package" '
            [.[] | select(.reason == "compiler-artifact"
                and .target.name == $package and .executable != null)
                | .executable] | unique |
            if length == 1 then .[0] else error("expected one executable") end
        ' "$output/build.jsonl")
        [[ -f "$executable" && -s "$output/image.map" ]]
        cp "$executable" "$output/image.$extension"
    )
    (
        cd "$output"
        sha256sum "image.$extension" >sha256.txt
        if [[ "$extension" == elf ]]; then
            readelf -W -h -l -S -s image.elf >elf-layout.txt
            nm --defined-only --format=posix --print-size image.elf >symbols.txt
            # Absolute VMA is not the interface. Compare each retained slot's
            # exact name, section class and object size without its address.
            awk '$1 ~ /^LIMEN_[A-Z0-9_]+$/ { print $1, $2, $4 }' symbols.txt |
                LC_ALL=C sort >bindings.txt
            for symbol in LIMEN_RISCV_MAJOR LIMEN_MAJOR_MATERIAL LIMEN_PROCESSOR_REGISTERS; do
                grep -E "^$symbol " bindings.txt >/dev/null
            done
            start=$(awk '$1 == "_major_stack_start" {print $3}' symbols.txt)
            end=$(awk '$1 == "_major_stack_end" {print $3}' symbols.txt)
            [[ "$start" =~ ^[[:xdigit:]]+$ && "$end" =~ ^[[:xdigit:]]+$ ]]
            (( 0x$end - 0x$start == 65536 ))
            (( 0x$start % 4096 == 0 && 0x$end % 16 == 0 ))
            printf 'start=%s\nend=%s\nbytes=%s\n' "$start" "$end" "$((0x$end - 0x$start))" >stack.txt
        else
            # PE boot copies have no COFF symbol table. The actual COFF
            # linker's map preserves publics and the owning segment number.
            # The map does not establish object sizes for PE.
            awk '$1 ~ /^[[:xdigit:]]+:[[:xdigit:]]+$/ && $2 ~ /^LIMEN_[A-Z0-9_]+$/ {
                split($1, parts, ":"); print $2, parts[1]
            }' image.map | LC_ALL=C sort >bindings.txt
            grep -E '^LIMEN_PROCESSOR_REGISTERS ' bindings.txt >/dev/null
        fi
        [[ -s bindings.txt ]]
        [[ $(awk '{print $1}' bindings.txt | uniq -d | wc -l) -eq 0 ]]
    )
}
build baseline "$baseline" 16076de00e5657720c440951d6be6f5dafc72260
build candidate "$candidate" 950c18d15384b5ee32ebbad97b9f101a8a23cd42
diff -u "$evidence/baseline/rustc.txt" "$evidence/candidate/rustc.txt"
diff -u "$evidence/baseline/cargo.txt" "$evidence/candidate/cargo.txt"
diff -u "$evidence/baseline/bindings.txt" "$evidence/candidate/bindings.txt" | tee "$evidence/binding-diff.txt"
printf 'Matched actual %s linked binding records (%s)\n' "$(wc -l <"$evidence/candidate/bindings.txt")" "$target / $profile"
