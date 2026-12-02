// A sample of GNU assembly for AArch64 and RISC-V, which write plain registers and `#` before an immediate.
	.arch armv8-a
	.text
	.align	2
	.global	add_one
	.type	add_one, %function
add_one:
	stp	x29, x30, [sp, #-16]!
	mov	x29, sp
	add	w0, w0, #1		// one more
	ldr	x1, =table
	adrp	x2, :got:table
	cmp	w0, #0x10
	b.eq	.Ldone
	fmov	d0, xzr
	ld1	{v0.4s}, [x1]
.Ldone:
	ldp	x29, x30, [sp], #16
	ret
	.size	add_one, .-add_one

	.option	norvc
riscv_add:
	addi	sp, sp, -16
	sd	ra, 8(sp)
	lui	a0, %hi(table)
	addi	a0, a0, %lo(table)
	fadd.d	fa0, fa1, ft2
	ld	ra, 8(sp)
	jr	ra

	.data
table:	.word	1, 2, 3	@ an ARM comment
