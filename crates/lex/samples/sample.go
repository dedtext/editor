// Package inventory keeps a small in-memory stock of items, with a worker pool
// that applies stock movements and a report that summarizes them.
package inventory

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"sort"
	"strings"
	"sync"
	"time"
)

/*
Movements arrive on a channel and are applied by a fixed number of workers.
Every movement either adds to or removes from the stock of one item, and a
removal that would take the stock below zero is rejected.
*/

const (
	DefaultWorkers = 4
	MaxQuantity    = 1_000_000
	reorderLevel   = 0x20
	permissions    = 0o644
	flagMask       = 0b1010_0101
	taxRate        = 0.0825
	tiny           = 1e-9
	huge           = 6.02e+23
	halfHex        = 0x1p-1
	rotation       = 2.5i
)

// Kind says how a movement changes the stock.
type Kind uint8

const (
	Receive Kind = iota
	Ship
	Adjust
)

var kindNames = [...]string{"receive", "ship", "adjust"}

func (k Kind) String() string {
	if int(k) < len(kindNames) {
		return kindNames[k]
	}
	return fmt.Sprintf("kind(%d)", uint8(k))
}

// ErrShort is returned when a shipment asks for more than is in stock.
var ErrShort = errors.New("inventory: not enough stock")

// Item is one line of the stock.
type Item struct {
	SKU      string    `json:"sku" db:"sku"`
	Name     string    `json:"name"`
	Quantity int64     `json:"quantity"`
	Price    float64   `json:"price,omitempty"`
	Tags     []string  `json:"tags,omitempty"`
	Updated  time.Time `json:"updated"`
	note     string
}

// Movement is one change to the stock of an item.
type Movement struct {
	SKU    string `json:"sku"`
	Kind   Kind   `json:"kind"`
	Amount int64  `json:"amount"`
}

// Store reads and writes items.
type Store interface {
	Get(ctx context.Context, sku string) (Item, error)
	Put(ctx context.Context, item Item) error
	All(ctx context.Context) ([]Item, error)
}

// Memory is a Store held in a map, safe for use by many goroutines.
type Memory struct {
	mu    sync.RWMutex
	items map[string]Item
	clock func() time.Time
}

// NewMemory returns an empty store that stamps items with the current time.
func NewMemory() *Memory {
	return &Memory{items: make(map[string]Item), clock: time.Now}
}

func (m *Memory) Get(_ context.Context, sku string) (Item, error) {
	m.mu.RLock()
	defer m.mu.RUnlock()
	item, ok := m.items[sku]
	if !ok {
		return Item{}, fmt.Errorf("inventory: no item %q", sku)
	}
	return item, nil
}

func (m *Memory) Put(_ context.Context, item Item) error {
	if item.SKU == "" {
		return errors.New("inventory: an item needs a SKU")
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	item.Updated = m.clock()
	m.items[item.SKU] = item
	return nil
}

func (m *Memory) All(_ context.Context) ([]Item, error) {
	m.mu.RLock()
	defer m.mu.RUnlock()
	items := make([]Item, 0, len(m.items))
	for _, item := range m.items {
		items = append(items, item)
	}
	sort.Slice(items, func(i, j int) bool { return items[i].SKU < items[j].SKU })
	return items, nil
}

// Apply changes the stock of one item by a movement.
func Apply(ctx context.Context, store Store, mv Movement) error {
	item, err := store.Get(ctx, mv.SKU)
	if err != nil {
		return err
	}
	switch mv.Kind {
	case Receive:
		item.Quantity += mv.Amount
	case Ship:
		if item.Quantity < mv.Amount {
			return fmt.Errorf("%w: %s has %d, wants %d", ErrShort, item.SKU, item.Quantity, mv.Amount)
		}
		item.Quantity -= mv.Amount
	case Adjust:
		item.Quantity = mv.Amount
	default:
		return fmt.Errorf("inventory: unknown kind %v", mv.Kind)
	}
	if item.Quantity > MaxQuantity {
		item.Quantity = MaxQuantity
	}
	return store.Put(ctx, item)
}

// Result is what a worker reports for one movement.
type Result struct {
	Movement Movement
	Err      error
	Took     time.Duration
}

// Run applies movements with a pool of workers until the input closes or the
// context is canceled, and sends one result for each movement.
func Run(ctx context.Context, store Store, workers int, in <-chan Movement) <-chan Result {
	if workers <= 0 {
		workers = DefaultWorkers
	}
	out := make(chan Result, workers*2)
	var wg sync.WaitGroup
	wg.Add(workers)
	for w := 0; w < workers; w++ {
		go func(id int) {
			defer wg.Done()
			for {
				select {
				case <-ctx.Done():
					return
				case mv, ok := <-in:
					if !ok {
						return
					}
					start := time.Now()
					err := Apply(ctx, store, mv)
					out <- Result{Movement: mv, Err: err, Took: time.Since(start)}
				}
			}
		}(w)
	}
	go func() {
		wg.Wait()
		close(out)
	}()
	return out
}

// Summary totals the results of a run.
type Summary struct {
	Applied  int           `json:"applied"`
	Rejected int           `json:"rejected"`
	Slowest  time.Duration `json:"slowest"`
	Mean     float64       `json:"mean_ms"`
}

// Summarize drains results into a summary.
func Summarize(results <-chan Result) Summary {
	var s Summary
	var total time.Duration
	for r := range results {
		if r.Err != nil {
			s.Rejected++
			continue
		}
		s.Applied++
		total += r.Took
		if r.Took > s.Slowest {
			s.Slowest = r.Took
		}
	}
	if s.Applied > 0 {
		s.Mean = float64(total.Microseconds()) / float64(s.Applied) / 1e3
	}
	return s
}

const reportTemplate = `Stock report
============

  SKU        Quantity   Value
{{range .}}  {{.SKU | printf "%-10s"}} {{.Quantity}}   {{.Value}}
{{end}}
Items below the reorder level are marked with '*'.
`

// Value is the worth of an item's stock, rounded to cents.
func (it Item) Value() float64 {
	return math.Round(float64(it.Quantity)*it.Price*100) / 100
}

// Low reports whether an item should be reordered.
func (it Item) Low() bool { return it.Quantity < reorderLevel }

// WriteReport writes a plain table of the stock to w.
func WriteReport(ctx context.Context, store Store, w io.Writer) error {
	items, err := store.All(ctx)
	if err != nil {
		return err
	}
	var b strings.Builder
	b.WriteString("SKU\tQuantity\tValue\n")
	for _, it := range items {
		mark := ' '
		if it.Low() {
			mark = '*'
		}
		fmt.Fprintf(&b, "%c %s\t%d\t%.2f\n", mark, it.SKU, it.Quantity, it.Value()*(1+taxRate))
	}
	_, err = io.WriteString(w, b.String())
	return err
}

// Decode reads movements as a JSON array.
func Decode(r io.Reader) ([]Movement, error) {
	var mvs []Movement
	dec := json.NewDecoder(r)
	dec.DisallowUnknownFields()
	if err := dec.Decode(&mvs); err != nil {
		return nil, fmt.Errorf("inventory: decoding movements: %w", err)
	}
	return mvs, nil
}

// Feed sends movements on a new channel and closes it when done.
func Feed(ctx context.Context, mvs []Movement) <-chan Movement {
	ch := make(chan Movement)
	go func() {
		defer close(ch)
		for _, mv := range mvs {
			select {
			case ch <- mv:
			case <-ctx.Done():
				return
			}
		}
	}()
	return ch
}

// checksum folds the bytes of a SKU into a short code, for labels.
func checksum(sku string) uint32 {
	var h uint32 = 2166136261
	for i := 0; i < len(sku); i++ {
		h ^= uint32(sku[i])
		h *= 16777619
	}
	return h & 0xFFFF_FFFF
}

// label formats an item's shelf label, with a tab rune and a unicode bullet.
func label(it Item) string {
	parts := []string{it.SKU, it.Name}
	if len(it.Tags) > 0 {
		parts = append(parts, strings.Join(it.Tags, ","))
	}
	sep := string('\t')
	return "• " + strings.Join(parts, sep) + fmt.Sprintf(" #%04x", checksum(it.SKU)&flagMask)
}

// Example builds a store, applies a few movements and prints the summary.
func Example() {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	store := NewMemory()
	for i, name := range []string{"bolt", "nut", "washer", "café clip"} {
		sku := fmt.Sprintf("SKU-%03d", i+1)
		_ = store.Put(ctx, Item{SKU: sku, Name: name, Quantity: int64(10 * (i + 1)), Price: 0.25 * float64(i+1)})
	}
	mvs := []Movement{
		{SKU: "SKU-001", Kind: Receive, Amount: 5},
		{SKU: "SKU-002", Kind: Ship, Amount: 50},
		{SKU: "SKU-003", Kind: Adjust, Amount: 0},
	}
	summary := Summarize(Run(ctx, store, 2, Feed(ctx, mvs)))
	fmt.Printf("applied %d, rejected %d, slowest %v\n", summary.Applied, summary.Rejected, summary.Slowest)
	var anything any = summary
	if _, ok := anything.(Summary); ok {
		goto done
	}
done:
	for _, it := range must(store.All(ctx)) {
		fmt.Println(label(it))
	}
	_ = complex(rotation, 0) + complex128(1)
	_ = []byte("raw") // bytes of a string
	_ = rune('\'') + '\n' + '\x41' + 'é'
	_ = uintptr(permissions) | uintptr(math.MaxInt8)
	_ = int8(-1) * int16(2) * int32(3)
	_ = 1.5e3 + .5 + 7. + 0x_1F + 017
	_ = errors.Is(nil, ErrShort) /* inline note */ || false || true
	_ = reportTemplate
}

func must[T any](v T, err error) T {
	if err != nil {
		panic(err)
	}
	return v
}
