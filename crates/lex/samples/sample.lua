#!/usr/bin/env lua
-- A small inventory module, with a queue, a parser and a few tests.

--[[
  The module keeps its items in a table by name.
  Each item has a count and a price in cents.
]]

local json = require "json"
local utf8 = require("utf8")

---@class Item
---@field name string
---@field count integer
---@field price number

---@class Inventory
local Inventory = {}
Inventory.__index = Inventory

local MAX <const> = 0x7FFFFFFF
local RATE <const> = 1.5e-2
local HALF = .5
local SHIFT = 0x1p4

---Creates an empty inventory.
---@return Inventory
function Inventory.new()
  local self = setmetatable({}, Inventory)
  self.items = {}
  self.log = {}
  return self
end

---Adds `count` of the item `name` at `price`.
---@param name string
---@param count integer
---@param price number
function Inventory:add(name, count, price)
  assert(type(name) == "string", "the name must be a string")
  local item = self.items[name]
  if item == nil then
    item = { name = name, count = 0, price = price }
    self.items[name] = item
  end
  item.count = math.min(item.count + count, MAX)
  self.log[#self.log + 1] = string.format("add %s x%d", name, count)
  return item
end

function Inventory:remove(name, count)
  local item = self.items[name]
  if not item or item.count < count then
    error(("not enough of '%s'"):format(name), 2)
  end
  item.count = item.count - count
  if item.count == 0 then
    self.items[name] = nil
  end
end

function Inventory:total()
  local sum = 0
  for _, item in pairs(self.items) do
    sum = sum + item.count * item.price
  end
  return sum * (1 + RATE)
end

function Inventory:names()
  local names = {}
  for name in pairs(self.items) do
    table.insert(names, name)
  end
  table.sort(names, function(a, b)
    return a:lower() < b:lower()
  end)
  return names
end

-- A queue of jobs, kept as two stacks.
local Queue = {}
Queue.__index = Queue

function Queue.new()
  return setmetatable({ first = 1, last = 0, jobs = {} }, Queue)
end

function Queue:push(job)
  self.last = self.last + 1
  self.jobs[self.last] = job
end

function Queue:pop()
  if self.first > self.last then
    return nil
  end
  local job = self.jobs[self.first]
  self.jobs[self.first] = nil
  self.first = self.first + 1
  return job
end

local function each_line(text)
  local at = 1
  return function()
    if at > #text then
      return nil
    end
    local stop = text:find("\n", at, true) or #text + 1
    local line = text:sub(at, stop - 1)
    at = stop + 1
    return line
  end
end

local function parse(text)
  local inventory = Inventory.new()
  for line in each_line(text) do
    local name, count, price = line:match("^(%w+)%s+(%d+)%s+([%d%.]+)$")
    if name then
      inventory:add(name, tonumber(count), tonumber(price))
    elseif line:match("^%s*#") or line == "" then
      goto continue
    else
      io.stderr:write("skipped: ", line, "\n")
    end
    ::continue::
  end
  return inventory
end

local SAMPLE = [==[
apple 3 0.5
pear 2 0.75
# a comment
plum 10 0.2
]==]

local GREETING = "hello, \"world\"\n\tand \z
                  the rest"
local ESCAPES = 'a\'b\\c\x41\u{48}\65'

local co = coroutine.wrap(function()
  for i = 1, 3 do
    coroutine.yield(i)
  end
end)

local function report(inventory)
  local lines = {}
  for _, name in ipairs(inventory:names()) do
    local item = inventory.items[name]
    lines[#lines + 1] = ("%-8s %4d %8.2f"):format(name, item.count, item.price)
  end
  return table.concat(lines, "\n") .. "\n" .. "total " .. inventory:total()
end

local ok, err = pcall(function()
  local inventory = parse(SAMPLE)
  inventory:remove("apple", 1)
  print(report(inventory))
  print(json.encode({ total = inventory:total(), half = HALF, shift = SHIFT }))
  print(co(), co(), co(), GREETING, ESCAPES, utf8.char(72, 105))
end)

if not ok then
  io.stderr:write(tostring(err), "\n")
  os.exit(1)
end

return { Inventory = Inventory, Queue = Queue, parse = parse }
