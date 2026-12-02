#lang racket/base
;; A shelf of items, with contracts on what it provides.
(require racket/contract racket/list
         (only-in racket/string string-join))
(provide (contract-out [restock (-> string? exact-nonnegative-integer? void?)]))

(struct item (name [count #:mutable]) #:transparent)

(define shelf (make-hash))

(define/contract (count-of name)
  (-> string? exact-nonnegative-integer?)
  (hash-ref shelf name 0))

(define (restock name n)
  (hash-set! shelf name (+ n (count-of name))))

#| A block comment #| that nests |# and ends here. |#

(define (report)
  (for ([(name count) (in-hash shelf)]
        #:when (positive? count))
    (printf "~a: ~a\n" name count))
  (for/list ([i (in-range 3)]) (* i i)))

(define (classify x)
  (match x
    [(? number?) 'number]
    [(list a b) #:when (equal? a b) 'pair]
    [_ 'other]))

#;(define (unused)
    (void))

(define pattern #rx"^[a-z]+$")
(define bytes #"raw")
(define table #hash((a . 1) (b . 2)))
(define chars (list #\a #\newline #\λ))
(define nums (list 1 -2.5 1/3 #xFF 1+2i))

(module+ test
  (require rackunit)
  (check-equal? (count-of "pears") 0))
