# Select the enclosing record or implementation for fields and methods.
def members:
  .inner | (.impl.items // .trait.items // .enum.variants //
    (try .struct.kind.plain.fields) // (try .struct.kind.tuple) //
    (try .variant.kind.struct.fields) // (try .variant.kind.tuple) // [])[]
  | select(. != null);

def item_name:
  if .inner.impl then
    (.inner.impl.for.resolved_path.path // "impl") +
    (if .inner.impl.trait then " as " + .inner.impl.trait.path else "" end)
  elif .inner.use then .inner.use.source + " as " + .inner.use.name
  else .name end;

if .format_version != 61 then error("review rustdoc schema") else . end
| [.index[] | select(.crate_id == 0 and (.span.filename // "" | startswith("server/src/")))] as $local
| (reduce $local[] as $item ({};
    reduce ($item | members) as $child (.;
      .[$child | tostring] = $item))) as $parent
| $local[]
| $parent[.id | tostring] as $owner
| select((.attrs + $owner.attrs) | index("automatically_derived") == null)
| select(.inner.impl == null and (.inner.use == null or .visibility == "public"))
| [.span.filename, .span.begin[], (.inner | keys[0]), ($owner | item_name), item_name,
   (.visibility | if type == "object" then .restricted.path else . end)]
| @tsv
