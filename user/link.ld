/* 사용자 프로그램 배치도.
 *
 * 모든 사용자 프로그램은 같은 가상 주소 0x80_0000_0000(L4 칸 1번의 시작)에서 시작해요.
 * 프로세스마다 주소 공간이 따로라서, 같은 주소를 써도 서로 부딪히지 않아요.
 *
 * 구역마다 4 KiB(페이지) 경계에서 시작하게 해서, 커널의 ELF 로더가 페이지마다
 * 권한을 다르게 줄 수 있게 해요.
 *   .text   코드      읽기 + 실행
 *   .rodata 상수      읽기만
 *   .data/.bss 변수   읽기 + 쓰기 (실행 금지)
 */
ENTRY(_start)

SECTIONS
{
    . = 0x0000008000000000;

    .text : { *(.text .text.*) }

    . = ALIGN(4096);
    .rodata : { *(.rodata .rodata.*) }

    . = ALIGN(4096);
    .data : { *(.data .data.*) *(.got .got.*) }
    .bss : { *(.bss .bss.*) *(COMMON) }

    /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) }
}
