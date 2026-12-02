#!r6rs
;;; A library of small list utilities, as R7RS writes one.
(define-library (inventory stock)
  (export restock count-of make-item item?)
  (import (scheme base) (scheme write))
  (begin
    ;; An item has a name and a count.
    (define-record-type item
      (make-item name count)
      item?
      (name item-name)
      (count item-count set-item-count!))

    #| A block comment
       #| that nests |#
       and ends here. |#

    (define shelf '())
    (define (restock name n)
      (let loop ((rest shelf))
        (cond ((null? rest)
               (set! shelf (cons (make-item name n) shelf)))
              ((string=? (item-name (car rest)) name)
               (set-item-count! (car rest) (+ n (item-count (car rest)))))
              (else (loop (cdr rest))))))

    (define (count-of name)
      (let ((found (assoc name (map (lambda (i) (cons (item-name i) (item-count i))) shelf))))
        (if found (cdr found) 0)))

    #;(define (unused x)
        (* x 2))

    (define-syntax swap!
      (syntax-rules ()
        ((_ a b) (let ((tmp a)) (set! a b) (set! b tmp)))))

    (define limits `(,(expt 2 10) #x1F #b101 #e1.5 -3/4 .5))
    (define flags (vector #t #f #true #\a #\space #\x41))
    (display "A string with an escape \" that
spans two lines.")
    (newline)))
