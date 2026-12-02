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
