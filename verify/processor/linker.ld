/* Keep the runner's declaration in the original read-only image segment. */
SECTIONS {
  .testenv : { KEEP(*(.testenv)) } :read_only
}
INSERT BEFORE .data;
