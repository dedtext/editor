/*
 * A sample of GNU assembly for x86-64, in AT&T's syntax, read through the C preprocessor.
 */
#include <asm/unistd.h>
#define STDOUT 1

	.file	"sample.c"
	.text
	.section	.rodata.str1.1,"aMS",@progbits,1
.LC0:
	.string	"hello, %s\n"
.LC1:
	.ascii	"tab\there\0"
	.byte	'a, 'b', 0x0a, 10

	.text
	.p2align 4
	.globl	main
	.type	main, @function
main:
.LFB0:
	.cfi_startproc
	pushq	%rbp			# save the frame
	movq	%rsp, %rbp
	subq	$16, %rsp
	movl	%edi, -4(%rbp)
	movq	%rsi, -16(%rbp)
	leaq	.LC0(%rip), %rdi
	movl	$0, %eax
	call	printf@PLT
	cmpl	$-1, -4(%rbp)
	je	1f
	rep movsb
	lock xaddl	%eax, (%rdx)
1:	movl	$STDOUT, %eax; ret
	xorl	%eax, %eax
	vmovdqu	(%rsi,%rcx,8), %ymm0
	leave
	.cfi_def_cfa 7, 8
	ret
	.cfi_endproc
.LFE0:
	.size	main, .-main

	.macro	push2 a, b
	pushq	\a
	pushq	\b
	.endm

#ifdef __linux__
	.section	.note.GNU-stack,"",@progbits
#endif
