//! The choices of how the atoms draw apart from their colors.

/// The content of `decorations.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Decorations {
    pub typehints: Typehints,
    pub structure: Structure,
}

/// The look of a server's hints in code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Typehints {
    /// Words in `subtle` on a pill of `sunken`.
    Sunken,
    /// Words near `muted` and faded punctuation on a pill a step from the code's ground.
    Raised,
    /// Names in the faded colors of the file's language on a [`Typehints::Raised`] pill.
    #[default]
    Colorful,
}

impl Typehints {
    pub const ALL: [Typehints; 3] = [Typehints::Sunken, Typehints::Raised, Typehints::Colorful];

    /// Names the look in the palette.
    pub fn name(self) -> &'static str {
        match self {
            Typehints::Sunken => "Sunken",
            Typehints::Raised => "Raised",
            Typehints::Colorful => "Colorful",
        }
    }
}

/// The look of the fields of a file's structure in its bytes.
///
/// Each look marks the fields next to the cursor's field, which are the members of its parent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Structure {
    /// A block in `subtle` around each field, and one in the accent around the cursor's.
    #[default]
    Boxes,
    /// The bytes outside the parent faded to about `subtle`.
    Spotlight,
    /// Fields in two greys by turns, like the rows of a table.
    Zebra,
    /// A strip under each row where a field of the parent starts or ends.
    ///
    /// The first row of a long field is pinned to the top while the rest of the field fills the view.
    Lens,
}

impl Structure {
    pub const ALL: [Structure; 4] =
        [Structure::Boxes, Structure::Spotlight, Structure::Zebra, Structure::Lens];

    /// Names the look in the palette.
    pub fn name(self) -> &'static str {
        match self {
            Structure::Boxes => "Boxes",
            Structure::Spotlight => "Spotlight",
            Structure::Zebra => "Zebra Stripes",
            Structure::Lens => "Lens",
        }
    }
}

/// Puts `decorations` in `ctx` for every atom to read through [`decorations`].
pub fn install_decorations(ctx: &egui::Context, decorations: Decorations) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, decorations));
}

/// Reads what [`install_decorations`] put in `ctx`, or [`Decorations::default`] where it put none.
///
/// Reading it locks the context's data, so a closure of `data` or `data_mut` never calls this.
pub fn decorations(ctx: &egui::Context) -> Decorations {
    ctx.data(|data| data.get_temp(egui::Id::NULL)).unwrap_or_default()
}
