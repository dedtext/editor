;;;; A shelf of items, in Common Lisp.
(defpackage #:inventory
  (:use #:cl)
  (:export #:restock #:count-of #:item))

(in-package #:inventory)

(defclass item ()
  ((name :initarg :name :accessor item-name)
   (count :initarg :count :initform 0 :accessor item-count))
  (:documentation "A thing on a shelf."))

(defvar *shelf* (make-hash-table :test #'equal)
  "The items on the shelf by their names.")

(defparameter *limit* 1000)

(defun restock (name &optional (n 1) &key (verbose nil))
  "Adds N more of NAME to the shelf."
  (let* ((old (gethash name *shelf* 0))
         (new (min *limit* (+ old n))))
    (when verbose
      (format t "~a: ~d -> ~d~%" name old new))
    (setf (gethash name *shelf*) new)))

(defmacro with-shelf ((var) &body body)
  `(let ((,var *shelf*))
     ,@body))

#| A block comment
   #| that nests |#
   and ends here. |#

(defgeneric describe-item (item)
  (:method ((i item))
    (format nil "~a (~d)" (item-name i) (item-count i))))

(defun count-of (name)
  (values (gethash name *shelf* 0)))

(defun totals ()
  (loop for count being the hash-values of *shelf*
        sum count into total
        finally (return (1+ total))))

#+sbcl (defun gc-now () (sb-ext:gc :full t))
#-sbcl (defun gc-now () nil)

(defstruct point (x 0.0 :type single-float) (y 0.0))

(defconstant +flags+ '(#\a #\Space #x1F #b101 1/2 -3.5e2 T NIL :done))
(print (mapcar #'1+ '(1 2 3)))
(print "A string with an escape \" that
spans two lines.")
(print '|a symbol with spaces|)
