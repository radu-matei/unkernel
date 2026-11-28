;; SPDX-License-Identifier: GPL-2.0-or-later
;; Copyright (C) 2026 Unkernel contributors
;; Component fragment. $main supplies the kernel's linear memory.
(import "unkernel:wasi-net/ethernet" (instance $ethernet
  (export "transmit" (func (param "frame" (list u8))))
  (export "receive" (func (result (list u8))))))
(core module $frame-buffer
  (memory (export "memory") 2 2)
  ;; The result of receive lives here until Linux has consumed the frame.
  (func (export "allocate") (param $old i32) (param i32 i32) (param $size i32) (result i32)
    (if (i32.or (local.get $old) (i32.gt_u (local.get $size) (i32.const 1514))) (then unreachable))
    (i32.const 69632)))
(core instance $frames (instantiate $frame-buffer))
(core func $send-frame (canon lower (func $ethernet "transmit") (memory (core memory $frames "memory"))))
(core func $next-frame (canon lower (func $ethernet "receive") (memory (core memory $frames "memory"))
  (realloc (core func $frames "allocate"))))
(core module $nic
  (import "frames" "memory" (memory $buf 2 2))
  (import "ram" "memory" (memory $ram 4096 65536))
  (import "net" "send" (func $send (param i32 i32)))
  (import "net" "next" (func $next (param i32)))
  (global $irq (mut i32) (i32.const 0))
  (global $enabled (mut i32) (i32.const 0))
  (func (export "set-irq") (param i64) (global.set $irq (i32.wrap_i64 (local.get 0))))
  (func $length (result i32)
    (if (i32.eqz (i32.load $buf (i32.const 73732))) (then (call $next (i32.const 73728))))
    (i32.load $buf (i32.const 73732)))
  (func $tick (export "tick")
    (if (global.get $enabled) (then
      (if (call $length) (then (i32.store $ram (global.get $irq)
        (i32.or (i32.load $ram (global.get $irq)) (i32.const 4))))))))
  (func (export "wasm_driver_net_init") (param $mac i64) (result i64)
    (i32.store $ram (i32.wrap_i64 (local.get $mac)) (i32.const 0x12005452))
    (i32.store16 $ram offset=4 (i32.wrap_i64 (local.get $mac)) (i32.const 0x5634))
    (global.set $enabled (i32.const 1)) (i64.const 0))
  (func (export "wasm_driver_net_send") (param $p i64) (param $n i64) (result i64)
    (if (i64.gt_u (local.get $n) (i64.const 65549)) (then (return (i64.const -1))))
    (memory.copy $buf $ram (i32.const 0) (i32.wrap_i64 (local.get $p)) (i32.wrap_i64 (local.get $n)))
    (call $send (i32.const 0) (i32.wrap_i64 (local.get $n)))
    (call $tick)
    (local.get $n))
  (func (export "wasm_driver_net_rx_len") (result i64) (i64.extend_i32_u (call $length)))
  (func (export "wasm_driver_net_recv") (param $p i64) (param $max i64) (result i64) (local $n i32)
    (local.set $n (i32.load $buf (i32.const 73732)))
    (if (i64.ne (local.get $p) (i64.const 0)) (then
      (if (i64.lt_u (local.get $max) (i64.extend_i32_u (local.get $n))) (then unreachable))
      (memory.copy $ram $buf (i32.wrap_i64 (local.get $p)) (i32.load $buf (i32.const 73728)) (local.get $n))))
    (i32.store $buf (i32.const 73732) (i32.const 0))
    (i64.extend_i32_u (local.get $n))))
(core instance $nic (instantiate $nic (with "frames" (instance $frames)) (with "ram" (instance $main))
  (with "net" (instance (export "send" (func $send-frame)) (export "next" (func $next-frame))))))

;; Instantiate after the kernel so the exported address comes from the exact kernel binary.
(core module $attach-nic
  (import "linux" "wasm_host_irqs" (global $irq i64))
  (import "nic" "set-irq" (func $set-irq (param i64)))
  (func $start (call $set-irq (global.get $irq)))
  (start $start))
