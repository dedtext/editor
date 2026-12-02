; A sample of NASM assembly for x86-64 Linux, in Intel's syntax.
%include "macros.inc"
%define SYS_WRITE 1
%define SYS_EXIT 60

%macro syscall3 4
	mov	rax, %1
	mov	rdi, %2
	mov	rsi, %3
	mov	rdx, %4
	syscall
%endmacro

	bits	64
	default	rel

section .data
msg	db	"Hello, world!", 10, 0
len	equ	$ - msg
path:	db	`a\tb\n`, 0
mask	dd	0FFh, 101b, 0x1F, $0A
	times	4 db 0

section .bss
buf:	resb	64

section .text
	global	_start
	extern	printf

_start:
	syscall3 SYS_WRITE, 1, msg, len
.loop:
	mov	eax, dword [rbx + rcx*4 + 8]
	movzx	ecx, byte [rsi]
	vaddps	ymm0, ymm1, [rel buf]
	rep	movsb
	cmp	r8d, 'q'
	jne	short .loop
	call	printf wrt ..plt
	MOV	RAX, SYS_EXIT
	xor	edi, edi
	syscall

struc point
	.x:	resd	1
	.y:	resd	1
endstruc
