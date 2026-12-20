# Expand grouped Rust use paths from git grep -n. Keep the parent prefix
# at each brace so a local occupancy::entry never becomes crate::entry.
function check(path) {
    sub(/^::/, "", path)
    sub(/::self$/, "", path)
    if (file ~ /^server\/src\/basis\//) {
        if (path !~ /^crate::(care|cross|custody|entry|span|units)(::|$)/) return
    } else if (file ~ /^server\/src\/custody\//) {
        if (path !~ /^crate::(care|cross|entry|span|units)(::|$)/ && path !~ /^units::/) return
    } else if (file ~ /^server\/src\/(cross\/|care\.rs$|span\.rs$)/) {
        if (path !~ /^crate::(entry|units)(::|$)/ && path !~ /^units::/) return
    } else {
        if (path !~ /^limen_treaty::units(::|$)/ &&
            path !~ /^(crate::)?units::(execution|communication)(::|$)/ &&
            path !~ /^(crate::)?units::(contract|request)::(Contract|Operation)::/ &&
            path !~ /^crate::units(::\*)?$/) return
    }
    print file ":" start ": prohibited import " path
    failed = 1
}

function imports(tree,    i, n, part, prefix, depth, token) {
    gsub(/[[:space:]]+as[[:space:]]+[[:alnum:]_]+/, "", tree)
    gsub(/[[:space:]]/, "", tree)
    gsub(/[{},;]/, " & ", tree)
    n = split(tree, token, " ")
    prefix[0] = ""
    depth = 0
    for (i = 1; i <= n; ++i) {
        if (token[i] == "{") {
            prefix[depth + 1] = prefix[depth] part
            ++depth
        } else if (token[i] ~ /^[,};]$/) {
            if (part != "") check(prefix[depth] part)
            if (token[i] == "}") --depth
        } else {
            part = token[i]
            continue
        }
        part = ""
    }
}

{
    if (file != $1) tree = ""
    file = $1
    line = $2
    sub(/^[^:]+:[0-9]+:/, "")
    sub(/\/\/.*/, "")
    if (tree == "") {
        if (!sub(/^[[:space:]]*(pub(\([^)]*\))?[[:space:]]+)?use[[:space:]]+/, "")) next
        start = line
    }
    tree = tree " " $0
    if (/;/) {
        imports(tree)
        tree = ""
    }
}
END { exit failed }
