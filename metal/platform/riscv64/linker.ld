/* RV64 ELF layout. The consuming image supplies the machine addresses. */
OUTPUT_ARCH(riscv)
ENTRY(_start)
EXTERN(_start)

PHDRS
{
  code PT_LOAD FLAGS(5);
  read_only PT_LOAD FLAGS(4);
  writable PT_LOAD FLAGS(6);
  stable_code PT_LOAD FLAGS(5);
  stable_read_only PT_LOAD FLAGS(4);
  stable_stack PT_LOAD FLAGS(6);
}

SECTIONS
{
  ASSERT(DEFINED(KERNEL_LOAD_ADDRESS), "image must provide KERNEL_LOAD_ADDRESS")
  ASSERT(DEFINED(DTB_WINDOW_START) && DEFINED(DTB_WINDOW_END), "image must provide the readable DTB window")
  ASSERT(DTB_WINDOW_START > 0 && DTB_WINDOW_END > DTB_WINDOW_START, "invalid readable DTB window")
  . = KERNEL_LOAD_ADDRESS;
  _kernel_base = .;

  .text : {
    KEEP(*(.text._start))
    *(.text .text.*)
  } :code

  .rodata ALIGN(0x1000) : {
    *(.rodata .rodata.* .srodata .srodata.*)
    *(.eh_frame_hdr .eh_frame)
  } :read_only

  .data ALIGN(0x1000) : {
    PROVIDE(__global_pointer$ = . + 0x800);
    *(.data .data.* .sdata .sdata.*)
    *(.got .got.*)
  } :writable

  .bss (NOLOAD) : ALIGN(0x1000) {
    /* Image stacks have their own page guards. Neither can be cleared
       after installing the first terminal vector. */
    . += 0x1000;
    _major_stack_start = .;
    KEEP(*(.bss.limen_major_stack))
    _major_stack_end = .;
    ASSERT(_major_stack_end > _major_stack_start && (_major_stack_end & 15) == 0,
           "image must supply a nonempty aligned major stack")
    . = ALIGN(0x1000);
    KEEP(*(.bss.limen_early_terminal))
    _bss_start = .;
    *(.bss .bss.* .sbss .sbss.*)
    *(COMMON)
    /* The fixed image owns complete leaf pages, including the tail. */
    . = ALIGN(0x1000);
    _bss_end = .;
  } :writable

  _limen_low_edge = ABSOLUTE(.);

  /* Optional high runtime pages. Their physical reservation remains part
     of the original loader image; the stable stack has a virtual guard. */
  .limen_stable_text 0xffffffc000000000 : AT(_limen_low_edge) {
    KEEP(*(.limen.stable.text))
    . = ALIGN(0x1000);
  } :stable_code
  .limen_stable_read 0xffffffc000001000 : AT(_limen_low_edge + SIZEOF(.limen_stable_text)) {
    KEEP(*(.limen.stable.read))
    . = ALIGN(0x1000);
  } :stable_read_only
  .limen_stable_stack 0xffffffc000003000 (NOLOAD) :
    AT(_limen_low_edge + SIZEOF(.limen_stable_text) + SIZEOF(.limen_stable_read)) {
    KEEP(*(.limen.stable.stack))
    . = ALIGN(0x1000);
  } :stable_stack

  ASSERT((SIZEOF(.limen_stable_text) == 0 && SIZEOF(.limen_stable_read) == 0
          && SIZEOF(.limen_stable_stack) == 0)
         || (SIZEOF(.limen_stable_text) == 0x1000 && SIZEOF(.limen_stable_read) == 0x1000
          && SIZEOF(.limen_stable_stack) >= 0x1000 && SIZEOF(.limen_stable_stack) <= 0x10000),
         "incomplete RV64 stable boot image")
  _kernel_edge = ABSOLUTE(_limen_low_edge + SIZEOF(.limen_stable_text)
                         + SIZEOF(.limen_stable_read) + SIZEOF(.limen_stable_stack));
}
