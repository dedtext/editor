# Writing a counter plugin

A plugin counts one more thing, such as sentences or emoji, alongside the built-in lines, words and bytes.

> Plugins run in the same process as `tally`. A plugin that panics takes the whole run down with it, so return an error instead.

## The trait

Every plugin implements `Count`, whose one method is given each chunk of a file in order:

```rust
pub trait Count {
    /// The name shown in the header of its column.
    fn name(&self) -> &str;
    /// Adds what `chunk` holds to the running total.
    fn feed(&mut self, chunk: &[u8]) -> Result<(), Error>;
    fn total(&self) -> u64;
}
```

A chunk may end in the middle of a character, so a plugin that reads UTF-8 keeps the bytes of a partial one for the next call.

## A worked example

The plugin below counts sentences by their ending punctuation. It is deliberately naive about abbreviations.

```python
import tally

class Sentences(tally.Count):
    name = "sentences"

    def __init__(self):
        self.n = 0

    def feed(self, chunk: bytes) -> None:
        self.n += sum(chunk.count(end) for end in (b".", b"!", b"?"))
```

### Registering it

1. Put the plugin in a crate of its own, named `tally-<name>`.
2. Add it to `plugins` in your `tally.toml`.
3. Run `tally --list-plugins` to check that it loaded.

### Testing it

Feed it a fixed text in chunks of every size from one byte to the whole text, and check that the *total* is the same each time. That catches nearly every bug at a chunk boundary.

#### Performance

A plugin's `feed` is on the hot path. Avoid allocating in it, and prefer `memchr` to a loop over bytes when you look for a single byte.
