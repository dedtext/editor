# ded

A dead-simple, fast, full-featured code editor with no telemetry, no auto-update, no marketplace and no AI.

    make install
    ded <folder>

![Three ded windows: a Rust project, the same project in green, and a purple one running an agent](docs/ded.png)

## License

`ded` is free software under [AGPL-3.0-or-later](LICENSE)

> Copyright (c) 2026 Alfred Jean LLC

The following crates are useful alone, and are available under MIT or Apache-2.0, at your option:

- [`crates/lex`](crates/lex) highlights the syntax of very large files
- [`crates/dissect`](crates/dissect) reads the structure of binary formats

Bundled fonts and assets keep their own licenses.  
Contributions are made under the terms in [CONTRIBUTING.md](CONTRIBUTING.md).

### Training AI on this code

A model trained on the AGPL code is understood here to be a work based on it.  
Weights trained on `ded` must be released under the AGPL as well.  
All rights over text and data mining of the AGPL code are reserved under Article 4(3) of Directive (EU) 2019/790.  
This adds no terms to the AGPL.
