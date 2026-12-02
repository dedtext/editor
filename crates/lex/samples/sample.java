// Package inventory keeps a small in-memory stock of items, with a worker pool
// that applies stock movements and a report that summarizes them.
package com.example.inventory;

import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/*
 * Movements arrive on a queue and are applied by a fixed number of workers.
 * Every movement either adds to or removes from the stock of one item, and a
 * removal that would take the stock below zero is rejected.
 */
public final class Inventory implements AutoCloseable {
    public static final int DEFAULT_WORKERS = 4;
    private static final long MAX_QUANTITY = 1_000_000L;
    private static final int REORDER_LEVEL = 0x20;
    private static final int FLAG_MASK = 0b1010_0101;
    private static final double TAX_RATE = 0.0825;
    private static final float EPSILON = 1e-9f;

    /** The kind of a movement, which decides the sign of its quantity. */
    public enum Kind {
        RECEIVE,
        SHIP,
        ADJUST;

        int sign() {
            return switch (this) {
                case RECEIVE, ADJUST -> 1;
                case SHIP -> -1;
            };
        }
    }

    public record Movement(String sku, Kind kind, long quantity, Instant at) {
        public Movement {
            if (quantity < 0 || quantity > MAX_QUANTITY) {
                throw new IllegalArgumentException("quantity out of range: " + quantity);
            }
        }
    }

    public sealed interface Outcome permits Applied, Rejected {}

    public record Applied(Movement movement, long stock) implements Outcome {}

    public record Rejected(Movement movement, String reason) implements Outcome {}

    private final Map<String, Long> stock = new HashMap<>();
    private final BlockingQueue<Movement> queue = new LinkedBlockingQueue<>();
    private final List<Outcome> outcomes = new ArrayList<>();
    private final ExecutorService workers;
    private volatile boolean closed = false;

    public Inventory(int count) {
        this.workers = Executors.newFixedThreadPool(count);
        for (int i = 0; i < count; i++) {
            workers.submit(this::drain);
        }
    }

    @Override
    public void close() throws InterruptedException {
        closed = true;
        workers.shutdown();
        if (!workers.awaitTermination(5, TimeUnit.SECONDS)) {
            workers.shutdownNow();
        }
    }

    public void submit(Movement movement) {
        queue.add(movement);
    }

    private void drain() {
        while (!closed || !queue.isEmpty()) {
            try {
                Movement movement = queue.poll(100, TimeUnit.MILLISECONDS);
                if (movement != null) {
                    record(apply(movement));
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return;
            }
        }
    }

    private synchronized Outcome apply(Movement movement) {
        long current = stock.getOrDefault(movement.sku(), 0L);
        long next = current + movement.kind().sign() * movement.quantity();
        if (next < 0) {
            return new Rejected(movement, "stock of '%s' would be %d".formatted(movement.sku(), next));
        }
        stock.put(movement.sku(), next);
        return new Applied(movement, next);
    }

    private synchronized void record(Outcome outcome) {
        outcomes.add(outcome);
    }

    public synchronized Optional<Long> stockOf(String sku) {
        return Optional.ofNullable(stock.get(sku));
    }

    @SuppressWarnings("unchecked")
    public synchronized String report(Duration window) {
        long applied = outcomes.stream().filter(o -> o instanceof Applied).count();
        long rejected = outcomes.size() - applied;
        char marker = applied > rejected ? '+' : '\'';
        String low = stock.entrySet().stream()
            .filter(e -> e.getValue() < REORDER_LEVEL)
            .map(Map.Entry::getKey)
            .sorted()
            .reduce("", (a, b) -> a.isEmpty() ? b : a + ", " + b);
        return """
            Report over %s %c
              applied:  %d
              rejected: %d
              low:      %s
              tax:      \"%.4f\"
            """.formatted(window, marker, applied, rejected, low, TAX_RATE * (FLAG_MASK & 0xFF));
    }

    public static void main(String[] args) throws Exception {
        try (var inventory = new Inventory(DEFAULT_WORKERS)) {
            Instant now = Instant.now();
            inventory.submit(new Movement("apple", Kind.RECEIVE, 120, now));
            inventory.submit(new Movement("pear", Kind.RECEIVE, 8, now));
            inventory.submit(new Movement("apple", Kind.SHIP, 30, now));
            inventory.submit(new Movement("pear", Kind.SHIP, 12, now));
            Thread.sleep(250);
            System.out.println(inventory.report(Duration.ofSeconds(1)));
        }
    }
}
