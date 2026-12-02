;; A small module with memory, a table, globals, a GC type and a few functions.
(module $sample
  (type $binop (func (param i32 i32) (result i32)))
  (type $point (struct (field $x (mut f64)) (field $y (mut f64))))
  (type $bytes (array (mut i8)))

  (import "env" "log" (func $log (param i32 i32)))
  (import "env" "memory" (memory 1 16))

  (global $counter (mut i32) (i32.const 0))
  (global $pi f64 (f64.const 3.141592653589793))
  (global $nan f32 (f32.const nan:0x200000))

  (table $ops 2 funcref)
  (elem (table $ops) (i32.const 0) func $add $sub)

  (data (i32.const 16) "Hello, \"WebAssembly\"!\n\00")

  (; A block comment (; that nests ;)
     and spans lines. ;)

  (func $add (type $binop)
    local.get 0
    local.get 1
    i32.add)

  (func $sub (type $binop)
    (i32.sub (local.get 0) (local.get 1)))

  (func $apply (export "apply") (param $op i32) (param $a i32) (param $b i32) (result i32)
    (call_indirect $ops (type $binop) (local.get $a) (local.get $b) (local.get $op)))

  (func $sum (export "sum") (param $from i32) (param $len i32) (result i64)
    (local $total i64)
    (local $end i32)
    (local.set $end (i32.add (local.get $from) (local.get $len)))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $from) (local.get $end)))
        (local.set $total
          (i64.add (local.get $total) (i64.load32_u offset=0 align=4 (local.get $from))))
        (local.set $from (i32.add (local.get $from) (i32.const 4)))
        (br $next)))
    (global.set $counter (i32.add (global.get $counter) (i32.const 1)))
    (local.get $total))

  (func $clamp (param $x f64) (param $lo f64) (param $hi f64) (result f64)
    (if (result f64) (f64.lt (local.get $x) (local.get $lo))
      (then (local.get $lo))
      (else
        (f64.min (local.get $x) (local.get $hi)))))

  (func $norm (param $p (ref $point)) (result f64)
    (f64.sqrt
      (f64.add
        (f64.mul (struct.get $point $x (local.get $p)) (struct.get $point $x (local.get $p)))
        (f64.mul (struct.get $point $y (local.get $p)) (struct.get $point $y (local.get $p))))))

  (func $splat (result v128)
    (i32x4.add (v128.const i32x4 1 2 3 4) (i32x4.splat (i32.const -7))))

  (func $hello (export "hello")
    (call $log (i32.const 16) (i32.const 22))
    (drop (memory.grow (i32.const 1)))
    (if (i32.eqz (global.get $counter)) (then unreachable)))

  (@custom "producers" "sample")
  (start $hello))

(assert_return (invoke "apply" (i32.const 0) (i32.const 2) (i32.const 3)) (i32.const 5))
(assert_trap (invoke "hello") "unreachable")
