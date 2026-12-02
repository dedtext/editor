(ns inventory.shelf
  "A shelf of items, kept in an atom."
  (:require [clojure.string :as str]
            [clojure.set :refer [union]])
  (:import (java.time Instant)))

;; The items on the shelf by their names.
(defonce shelf (atom {}))

(def ^:dynamic *limit* 1000)

(defrecord Item [name count])

(defprotocol Priced
  (price [this] "Its price in dollars."))

(defn restock
  "Adds `n` more of `name` to the shelf."
  ([name] (restock name 1))
  ([name n]
   (swap! shelf update name (fnil + 0) n)))

(defn- count-of [name]
  (get @shelf name 0))

(defmulti describe :kind)
(defmethod describe :fruit [{:keys [name]}]
  (str "fruit " name))

(defn report []
  (doseq [[name count] (sort-by val @shelf)
          :when (pos? count)]
    (println (format "%s: %d" name count)))
  (->> (vals @shelf)
       (filter even?)
       (map #(* % %))
       (reduce + 0)))

#_(defn unused [x]
    (* x 2))

(comment
  (restock "pears" 3))

(def pattern #"^[a-z]+$")
(def chars [\a \newline \u00e9 \space])
(def nums [1 -2.5 1/3 0xFF 2r101 1.5M 7N ##Inf])
(def flags #{true false nil :done ::local})
(def when-made #inst "2024-01-01T00:00:00Z")
(def platform #?(:clj "jvm" :cljs "js"))

(defmacro with-limit [n & body]
  `(binding [*limit* ~n]
     ~@body))

(println "A string with an escape \" that
spans two lines.")
