# tally

A small, fast command-line counter for words, lines and bytes, with no configuration and no dependencies.

    cargo install tally
    tally <file>...

## Usage

Run `tally` with one or more files. It prints one line per file and a total when there is more than one.

```sh
$ tally src/*.rs
  1204  lines   src/main.rs
   388  lines   src/count.rs
  1592  lines   total
```

Pass `--words` or `--bytes` to count those instead. See `tally --help` for every flag.

## License

MIT or Apache-2.0, at your option.
