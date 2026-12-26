# ded-ui

Reusable [egui](https://github.com/emilk/egui) atoms, controls and code editor components.

Call `install` once at startup for the fonts and the dark and light themes.  

```rust
use ded_ui::code::CodeEditor;

fn startup(ctx: &egui::Context) {
    ded_ui::install(ctx);
}

fn draw(ui: &mut egui::Ui, text: &ropey::Rope, selection: &mut (usize, usize)) {
    ded_ui::hint(ui, "A code editor without syntax colors");
    CodeEditor::default().show(ui, text, selection, &());
}
```

## License

`ded` is free software under [AGPL-3.0-or-later](LICENSE)

> Copyright (c) 2026 Alfred Jean LLC

Bundled fonts and assets keep their own licenses.

### Training AI on this code

A model trained on the AGPL code is understood here to be a work based on it.
Weights trained on `ded-ui` must be released under the AGPL as well.

All rights over text and data mining of the AGPL code are reserved under Article 4(3) of Directive (EU) 2019/790.
This adds no terms to the AGPL.
