; (42단계) ISO의 BIOS 부트 프로그램: El Torito "흉내 없음" 항목으로 0x7c00에 올라와요.
;
; 왜 필요한가요? El Torito의 "하드 디스크 흉내"는 펌웨어마다 int 13h 확장(ah=41h, 42h)을 안 줄 수 있어요
; (QEMU의 SeaBIOS가 그래요). bootloader 0.11의 BIOS 단계들은 그 확장으로만 디스크를 읽어서 멈춰요("!y").
; 그래서 이 작은 프로그램이 스스로 흉내를 내요.
;
;  1. 기본 메모리 맨 위 4 KiB를 떼어(BIOS 자료 0x413을 줄여요) 아래 "상주" 부분을 옮기고 int 13h를 가로채요.
;  2. 가짜 하드 디스크 번호(0x80 + 지금 하드 디스크 수)를 만들어요. 그 번호로 오는 ah=41h(확장 있음),
;     ah=42h(LBA로 읽기), ah=00h(재설정)만 받아서, 512바이트 섹터 번호를 CD의 2048바이트 섹터로 바꿔 읽어요.
;     다른 번호와 다른 기능은 원래 int 13h로 넘겨요.
;  3. 디스크 이미지(build.rs의 BIOS 이미지, MBR)의 첫 섹터를 0x7c00에 놓고 DL=가짜 번호로 뛰어요.
;     그다음은 디스크 이미지로 켤 때와 똑같아요.
;
; 디스크 이미지가 ISO 안 어디에 있는지는 tools/mkiso.py가 맨 끝 "FXISOBT1" 뒤 u32(CD 섹터 번호)에 적어요.
; 빌드: nasm -f bin -o isoboot.bin tools/isoboot.asm  (mkiso.py 안에 그 바이트가 들어 있어요. 고치면 다시 넣으세요)

bits 16
org 0x7c00

start:
    cli
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7c00
    jmp 0:main                      ; CS:IP를 0:7cxx로 맞춰요(펌웨어에 따라 07c0:0000으로 올 수 있어요)
main:
    sti
    cld
    mov [cd_drive], dl
    ; 가짜 디스크 번호 = 0x80 + 하드 디스크 수(BIOS 자료 0x475)
    mov al, [0x475]
    add al, 0x80
    mov [vdrive], al
    ; 기본 메모리 맨 위 4 KiB 떼기
    mov ax, [0x413]
    sub ax, 4
    mov [0x413], ax
    shl ax, 6                       ; KiB -> 문단(16바이트)
    mov [res_seg], ax
    mov [rd_seg], ax
    ; 원래 int 13h 벡터 기억
    mov ax, [0x13*4]
    mov [old13], ax
    mov ax, [0x13*4+2]
    mov [old13+2], ax
    ; 상주 부분 옮기기
    mov es, [res_seg]
    mov si, res_start
    xor di, di
    mov cx, res_end - res_start
    rep movsb
    ; int 13h 가로채기
    cli
    mov word [0x13*4], handler - res_start
    mov ax, [res_seg]
    mov [0x13*4+2], ax
    sti
    ; 디스크 이미지의 MBR(가짜 디스크 LBA 0)을 0:0600에 읽어요. 0x7c00에는 지금 이 프로그램이 있어요.
    xor ax, ax
    mov es, ax
    mov si, dap0
    mov ah, 0x42
    mov dl, [vdrive]
    int 0x13
    jc fail
    ; 상주 부분의 "옮기고 뛰기"로 가요(거기서 0:0600 -> 0:7c00으로 복사하고 0:7c00으로 뛰어요)
    mov dl, [vdrive]
    push word [res_seg]
    push word go - res_start
    retf

fail:
    mov si, msg
.next:
    lodsb
    test al, al
    jz .halt
    mov ah, 0x0e
    xor bx, bx
    int 0x10
    jmp .next
.halt:
    hlt
    jmp .halt

msg: db "Ferrox ISO: cannot read the boot image", 13, 10, 0

align 4
dap0:
    db 0x10, 0
    dw 1                            ; 섹터 1개
    dw 0x0600, 0                    ; 0:0600
    dq 0                            ; LBA 0

; ---- 상주 부분: 0 번지부터 돈다고 보고(CS = 상주 세그먼트) 모든 주소를 res_start 기준으로 써요 ----
align 16
res_start:

go:                                 ; DL = 가짜 디스크 번호
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov si, 0x0600
    mov di, 0x7c00
    mov cx, 256
    rep movsw
    jmp 0:0x7c00

handler:
    cmp dl, [cs:vdrive - res_start]
    je .mine
    jmp far [cs:old13 - res_start]
.mine:
    cmp ah, 0x41
    je .f41
    cmp ah, 0x42
    je .f42
    cmp ah, 0x00
    je .ok
    mov ah, 0x01                    ; 모르는 기능
    jmp .err
.f41:
    mov bx, 0xaa55
    mov ah, 0x30                    ; 확장 3.0
    mov cx, 1                       ; 1 = DAP로 읽기 됨
    jmp .ok_keep_ah
.f42:
    pushad
    push ds
    push es
    ; DS:SI = DAP. 섹터 수, 목적지, LBA(64비트: 위 32비트가 0이 아니면 오류)
    mov [cs:dap_off - res_start], si
    mov [cs:dap_seg - res_start], ds
    movzx ecx, word [si+2]
    mov [cs:want - res_start], cx
    mov di, [si+4]
    mov bx, [si+6]
    mov eax, [si+8]
    cmp dword [si+12], 0
    jne .range
    ; LBA + 개수가 가짜 디스크 크기(mkiso.py가 적은 섹터 수)를 넘으면 읽지 않아요
    mov edx, eax
    add edx, ecx
    jc .range
    cmp edx, [cs:img_sectors - res_start]
    ja .range
    ; 목적지를 세그먼트:0~15로 고쳐요. 그러면 32 KiB를 읽어도 오프셋이 64 KiB를 넘어 감기지 않아요
    mov dx, di
    shr dx, 4
    add bx, dx
    and di, 15
    push cs
    pop ds                          ; 이제 DS = 상주 세그먼트
.loop:
    test cx, cx
    jz .done
    ; 빠른 길: LBA가 4의 배수이고 4섹터 이상 남았으면 CD 섹터(2048바이트) 여러 개를 목적지로 바로 읽어요
    test al, 3
    jnz .slow
    cmp cx, 4
    jb .slow
    push eax
    push cx
    shr cx, 2
    cmp cx, 16
    jbe .n_ok
    mov cx, 16
.n_ok:
    ; 물리 주소의 64 KiB 경계를 넘지 않게: 경계까지 남은 CD 섹터 수로 줄여요(한 섹터도 안 되면 느린 길)
    mov dx, bx
    shl dx, 4
    add dx, di                      ; 물리 주소의 아래 16비트
    neg dx                          ; 경계까지 남은 바이트(0이면 64 KiB 전부라 줄일 것 없음)
    jz .n_go
    shr dx, 11
    jnz .n_min
    pop cx
    pop eax
    jmp .slow
.n_min:
    cmp cx, dx
    jbe .n_go
    mov cx, dx
.n_go:
    mov edx, eax
    shr edx, 2
    add edx, [img_lba - res_start]
    mov [rd_lba - res_start], edx
    mov dword [rd_lba - res_start + 4], 0
    mov [rd_cnt - res_start], cx
    mov [rd_off - res_start], di
    mov [rd_seg - res_start], bx
    mov si, rd_dap - res_start
    mov dl, [cd_drive - res_start]
    mov ah, 0x42
    push cx                         ; 부탁한 CD 섹터 수(펌웨어가 cx를 바꿔도 되게)
    pushf
    call far [old13 - res_start]
    pop cx                          ; pop은 CF를 안 바꿔요
    ; 읽은 개수(펌웨어가 DAP에 적어 줘요). 그다음 기본값(바운스 버퍼, 1섹터)으로 되돌려요
    mov dx, [rd_cnt - res_start]
    mov word [rd_cnt - res_start], 1
    mov word [rd_off - res_start], bounce - res_start
    push cs
    pop word [rd_seg - res_start]
    jc .fail
    ; 0개 읽음이나 부탁한 것보다 많이 읽었다는 답은 오류로 봐요(끝없이 돌지 않게)
    test dx, dx
    jz .fail
    cmp dx, cx
    ja .fail
    mov cx, dx
    shl dx, 7                       ; CD 섹터 하나 = 0x80 문단
    add bx, dx
    pop dx                          ; 원래 cx
    pop eax
    shl cx, 2
    sub dx, cx
    movzx ecx, cx
    add eax, ecx
    mov cx, dx
    jmp .loop
.slow:
    push eax
    push cx
    ; CD 섹터 = 이미지 시작 + LBA/4, 그 안의 자리 = (LBA%4)*512
    mov edx, eax
    shr edx, 2
    add edx, [img_lba - res_start]
    cmp edx, [cached - res_start]
    je .have
    mov [rd_lba - res_start], edx
    mov dword [rd_lba - res_start + 4], 0
    mov si, rd_dap - res_start
    mov dl, [cd_drive - res_start]
    mov ah, 0x42
    pushf
    call far [old13 - res_start]
    jc .fail
    cmp word [rd_cnt - res_start], 1
    jne .fail
    mov edx, [rd_lba - res_start]
    mov [cached - res_start], edx
.have:
    pop cx
    pop eax
    push eax
    push cx
    and ax, 3
    shl ax, 9
    mov si, bounce - res_start
    add si, ax
    mov es, bx
    push di
    mov cx, 256
    rep movsw
    pop di
    add bx, 0x20                    ; 목적지 512바이트 앞으로
    pop cx
    pop eax
    inc eax
    dec cx
    jmp .loop
.fail:
    pop cx
    pop eax
    ; 다 읽은 섹터 수(부탁한 수 - 남은 수)를 DAP에 적어 돌려줘요
    mov dx, [want - res_start]
    sub dx, cx
    lds si, [dap_off - res_start]
    mov [si+2], dx
    pop es
    pop ds
    popad
    mov ah, 0x04                    ; 섹터를 못 읽음
    jmp .err
.range:
    lds si, [cs:dap_off - res_start]
    mov word [si+2], 0
    pop es
    pop ds
    popad
    mov ah, 0x01                    ; 잘못된 요청(디스크 밖)
    jmp .err
.done:
    pop es
    pop ds
    popad
.ok:
    xor ah, ah
.ok_keep_ah:
    push bp
    mov bp, sp
    and byte [bp+6], 0xfe           ; CF = 0
    pop bp
    iret
.err:
    push bp
    mov bp, sp
    or byte [bp+6], 1               ; CF = 1
    pop bp
    iret

align 4
old13:    dd 0
cached:   dd 0xffffffff
cd_drive: db 0
vdrive:   db 0
align 4
rd_dap:
    db 0x10, 0
rd_cnt: dw 1
rd_off: dw bounce - res_start
rd_seg: dw 0                        ; 옮긴 뒤 상주 세그먼트로 채워요(아래)
rd_lba: dq 0
dap_off:  dw 0                      ; 들어온 DAP의 자리(lds로 읽으니 off, seg 순서)
dap_seg:  dw 0
want:     dw 0                      ; 부탁받은 섹터 수
res_seg:  dw 0
magic:    db "FXISOBT1"
img_lba:  dd 0                      ; mkiso.py가 채워요: 디스크 이미지의 CD 섹터 번호
img_sectors: dd 0                   ; mkiso.py가 채워요: 가짜 디스크의 512바이트 섹터 수
align 16
bounce:                             ; CD 섹터 하나(2048바이트)를 읽는 곳. 상주 영역 안이지만 파일에는 없어요
res_end:
