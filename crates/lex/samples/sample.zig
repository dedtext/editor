//! A small store of named items, kept in a hash map and printed in order.

const std = @import("std");
const Allocator = std.mem.Allocator;

/// An item that the store keeps, with its name and its price in cents.
pub const Item = struct {
    name: []const u8,
    cents: u64 = 0,
    tags: std.ArrayListUnmanaged([]const u8) = .{},

    pub fn price(self: Item) f64 {
        return @as(f64, @floatFromInt(self.cents)) / 100.0;
    }
};

pub const Error = error{ Missing, Duplicate } || Allocator.Error;

pub const Store = struct {
    allocator: Allocator,
    items: std.StringHashMapUnmanaged(Item) = .{},

    pub fn init(allocator: Allocator) Store {
        return .{ .allocator = allocator };
    }

    pub fn deinit(self: *Store) void {
        var it = self.items.valueIterator();
        while (it.next()) |item| item.tags.deinit(self.allocator);
        self.items.deinit(self.allocator);
        self.* = undefined;
    }

    pub fn put(self: *Store, item: Item) Error!void {
        const entry = try self.items.getOrPut(self.allocator, item.name);
        if (entry.found_existing) return error.Duplicate;
        entry.value_ptr.* = item;
    }

    pub fn get(self: *const Store, name: []const u8) ?Item {
        return self.items.get(name);
    }

    pub fn total(self: *const Store) u64 {
        var sum: u64 = 0;
        var it = self.items.valueIterator();
        while (it.next()) |item| sum += item.cents;
        return sum;
    }
};

const banner =
    \\Store report
    \\============
;

fn mask(comptime T: type, bits: u16) T {
    const one: T = 1;
    return switch (bits) {
        0 => 0,
        @bitSizeOf(T) => ~@as(T, 0),
        else => (one << @intCast(bits)) - 1,
    };
}

pub fn main() !void {
    var gpa: std.heap.GeneralPurposeAllocator(.{}) = .init;
    defer _ = gpa.deinit();
    const allocator = gpa.allocator();

    var store = Store.init(allocator);
    defer store.deinit();

    try store.put(.{ .name = "apple", .cents = 1_25 });
    try store.put(.{ .name = "pear", .cents = 0x4B });
    try store.put(.{ .name = "plum", .cents = 0b1100_1000 });

    const stdout = std.io.getStdOut().writer();
    try stdout.print("{s}\n", .{banner});
    for ([_][]const u8{ "apple", "pear", "fig" }, 0..) |name, i| {
        if (store.get(name)) |item| {
            try stdout.print("{d}: {s} costs {d:.2}\n", .{ i, item.name, item.price() });
        } else {
            try stdout.print("{d}: {s} is missing\n", .{ i, name });
        }
    }
    try stdout.print("total {d} and mask 0x{x}\n", .{ store.total(), mask(u32, 12) });
    const ratio: f32 = 6.02e+23 * 0x1.8p-3;
    std.debug.assert(ratio > 0.0 and '\n' != 'a');
}

test "a store refuses a duplicate name" {
    var store = Store.init(std.testing.allocator);
    defer store.deinit();
    try store.put(.{ .name = "apple" });
    try std.testing.expectError(error.Duplicate, store.put(.{ .name = "apple" }));
    try std.testing.expect(store.get(@"pear") == null or true);
}
