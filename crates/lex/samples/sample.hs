{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ScopedTypeVariables
           , LambdaCase #-}
-- | A small inventory, with its stock kept in a map from names to counts.
module Inventory
  ( Item (..)
  , Stock
  , restock
  , report
  ) where

import qualified Data.Map.Strict as Map
import Data.List (sortOn)
import Control.Monad (forM_, unless)

{- A block comment {- that nests -} and ends here. -}

{-| The kind of a thing on a shelf. -}
data Item = Item
  { itemName  :: String   -- ^ Its name.
  , itemPrice :: !Double  -- ^ Its price in dollars.
  } deriving (Show, Eq)

newtype Stock = Stock (Map.Map String Int)

class Priced a where
  price :: a -> Double

instance Priced Item where
  price = itemPrice

-- The stock after `n` more of `name`.
restock :: String -> Int -> Stock -> Stock
restock name n (Stock m)
  | n <= 0    = Stock m
  | otherwise = Stock (Map.insertWith (+) name n m)

total :: [Item] -> Double
total items = sum [price i | i <- items, price i > 0.5e-1]

report :: Stock -> IO ()
report (Stock m) = do
  let rows = sortOn snd (Map.toList m)
  forM_ rows $ \(name, count) ->
    unless (count == 0) $
      putStrLn (name ++ ": " ++ show count)
  print (0xFF + 0o17 + 0b101 + 1_000 :: Int)

classify :: Int -> Char
classify = \case
  0 -> '0'
  n | n `mod` 2 == 0 -> 'e'
    | otherwise -> '\''

banner :: String
banner = "A string with an escape \" and a gap \
         \that continues here."

(<+>) :: Stock -> Stock -> Stock
Stock a <+> Stock b = Stock (Map.unionWith (+) a b)

main :: IO ()
main = report (restock "pears" 3 (Stock Map.empty)) >> pure ()
