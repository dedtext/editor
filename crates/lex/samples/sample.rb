# frozen_string_literal: true

require "json"
require "set"
require_relative "support/clock"

=begin
An inventory of goods kept in named bins.

Each bin holds items with a quantity and a unit price, and the inventory
reports totals, low stock and a plain text summary.
=end

module Storage
  VERSION = "1.4.2"
  DEFAULT_LIMIT = 1_000
  RATIO = 0.75
  MASK = 0xFF_FF
  FLAGS = 0b1010_0110
  MODE = 0o755
  EPSILON = 1.0e-9
  THIRD = 1/3r
  UNIT = 2i

  class Error < StandardError; end
  class MissingBin < Error; end

  class OverCapacity < Error
    attr_reader :bin, :requested

    def initialize(bin, requested)
      @bin = bin
      @requested = requested
      super("bin #{bin.name} cannot hold #{requested} more items")
    end
  end

  # One kind of good, with how many there are and what each costs.
  Item = Struct.new(:sku, :name, :quantity, :price, keyword_init: true) do
    def total
      quantity * price
    end

    def low?(threshold = 5)
      quantity <= threshold
    end

    def to_h
      { sku: sku, name: name, quantity: quantity, price: price.round(2) }
    end
  end

  class Bin
    include Enumerable

    attr_reader :name, :capacity
    attr_accessor :label

    @@created = 0

    def self.created
      @@created
    end

    def initialize(name, capacity: DEFAULT_LIMIT, label: nil)
      @name = name.to_s
      @capacity = Integer(capacity)
      @label = label || name.to_s.capitalize
      @items = {}
      @@created += 1
    end

    def each(&block)
      return enum_for(:each) unless block_given?

      @items.each_value(&block)
    end

    def size
      @items.values.sum(&:quantity)
    end

    def empty?
      @items.empty?
    end

    def full?
      size >= capacity
    end

    def add(item)
      raise OverCapacity.new(self, item.quantity) if size + item.quantity > capacity

      existing = @items[item.sku]
      if existing
        existing.quantity += item.quantity
      else
        @items[item.sku] = item.dup
      end
      self
    end

    def remove(sku, count = 1)
      item = @items.fetch(sku) { raise KeyError, "no item #{sku.inspect} in #{name}" }
      item.quantity -= count
      @items.delete(sku) if item.quantity <= 0
      item
    end

    def [](sku)
      @items[sku]
    end

    def ==(other)
      other.is_a?(Bin) && other.name == name
    end

    def to_s
      "#<Bin #{name} #{size}/#{capacity}>"
    end

    private

    def matching(pattern)
      @items.values.select { |item| item.name =~ pattern }
    end
  end

  class Inventory
    include Enumerable

    LOW_STOCK = 5
    CATEGORIES = %w[tools parts paint fabric].freeze
    STATES = %i[open closed archived].freeze

    def initialize(clock: Support::Clock.new)
      @bins = Hash.new { |hash, key| hash[key] = Bin.new(key) }
      @clock = clock
      @log = []
    end

    def each(&)
      @bins.each_value(&)
    end

    def bin(name)
      @bins[name.to_sym]
    end

    def stock(name, **attributes)
      item = Item.new(**attributes)
      bin(name).add(item)
      record(:stock, name, item.sku, item.quantity)
      item
    rescue OverCapacity => error
      record(:refused, name, error.requested)
      nil
    end

    def take(name, sku, count = 1)
      bin(name).remove(sku, count).tap do |item|
        record(:take, name, sku, count)
      end
    end

    def total_value
      sum { |bin| bin.sum(&:total) }
    end

    def low_stock(threshold = LOW_STOCK)
      flat_map { |bin| bin.select { |item| item.low?(threshold) } }
        .sort_by { |item| [item.quantity, item.name] }
    end

    def find(pattern)
      pattern = Regexp.new(Regexp.escape(pattern), Regexp::IGNORECASE) if pattern.is_a?(String)
      flat_map { |bin| bin.send(:matching, pattern) }
    end

    def skus_like(prefix)
      flat_map(&:to_a).map(&:sku).grep(/\A#{prefix}-\d{3,}\z/i)
    end

    def summary
      lines = map do |bin|
        format("%-12s %5d %10.2f", bin.label, bin.size, bin.sum(&:total))
      end
      <<~TEXT
        Inventory at #{@clock.now.strftime("%Y-%m-%d %H:%M")}
        #{"-" * 30}
        #{lines.join("\n")}
        #{"-" * 30}
        Total value: #{"%.2f" % total_value}
      TEXT
    end

    def to_json(*args)
      {
        bins: map { |bin| { name: bin.name, items: bin.map(&:to_h) } },
        value: total_value,
        "generated_at" => @clock.now.to_i,
      }.to_json(*args)
    end

    def history(since: nil)
      return @log.dup if since.nil?

      @log.select { |entry| entry[:at] >= since }
    end

    private

    def record(action, *details)
      @log << { action: action, details: details, at: @clock.now }
    end
  end

  module Report
    module_function

    HEADER = 'SKU      Name                 Qty     Price'
    NOTICE = "Items marked with an asterisk are low on stock.
Restock them before the end of the week, or move them
to a bin with more room."

    def table(inventory, out: $stdout)
      out.puts HEADER
      out.puts "=" * HEADER.length
      inventory.each do |bin|
        bin.each do |item|
          marker = item.low? ? "*" : " "
          out.printf("%-8s %-20s %4d %9.2f%s\n", item.sku, item.name, item.quantity, item.price, marker)
        end
      end
      out.puts NOTICE unless inventory.low_stock.empty?
    end

    def csv(inventory)
      rows = inventory.flat_map do |bin|
        bin.map { |item| [bin.name, item.sku, item.name, item.quantity, item.price].join(",") }
      end
      (["bin,sku,name,quantity,price"] + rows).join("\n")
    end

    def classify(item)
      case item.quantity
      when 0 then :empty
      when 1..LOW then :low
      when 10...100 then :steady
      else :plenty
      end
    end

    LOW = 9
  end
end

if $PROGRAM_NAME == __FILE__
  inventory = Storage::Inventory.new
  inventory.stock(:north, sku: "T-001", name: "Hammer", quantity: 12, price: 14.5)
  inventory.stock(:north, sku: "T-002", name: "Chisel set", quantity: 3, price: 32.0)
  inventory.stock(:south, sku: "P-104", name: "Hinge, brass", quantity: 240, price: 0.85)
  inventory.stock(:south, sku: "F-310", name: 'Canvas "heavy"', quantity: 4, price: 11.25)
  inventory.stock(:east, sku: "C-777", name: "Blue enamel", quantity: 18, price: 7.99)

  inventory.take(:north, "T-001", 2)
  inventory.take(:south, "P-104", 40)

  Storage::Report.table(inventory)
  puts
  puts inventory.summary

  low = inventory.low_stock
  puts "Low stock: #{low.map(&:name).join(", ")}" unless low.empty?

  matches = inventory.find("hinge")
  warn "nothing matched" if matches.empty?

  query = <<-SQL
    SELECT sku, quantity
    FROM items
    WHERE quantity < #{Storage::Inventory::LOW_STOCK}
  SQL
  puts query.lines.map(&:strip).reject(&:empty?).join(" ")

  totals = inventory.each_with_object(Hash.new(0)) do |bin, sums|
    sums[bin.name] += bin.sum(&:total)
  end
  totals.each_pair { |name, value| puts "#{name.ljust(8)} #{value.round(2)}" }

  grouped = inventory.flat_map(&:to_a).group_by { |item| Storage::Report.classify(item) }
  grouped.each do |kind, items|
    puts "#{kind}: #{items.size}"
  end

  begin
    inventory.bin(:west).add(Storage::Item.new(sku: "X-1", name: "Crate", quantity: 5_000, price: 1))
  rescue Storage::OverCapacity => e
    warn "refused: #{e.message}"
  ensure
    puts "bins created: #{Storage::Bin.created}"
  end

  ratio = (inventory.total_value / 100.0).floor(1)
  half = ratio / 2
  shifted = Storage::MASK >> 4 & Storage::FLAGS
  puts [ratio, half, shifted, Storage::THIRD, Storage::EPSILON].inspect
  puts `echo done`.chomp
end
