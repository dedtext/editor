use super::*;
use crate::media::images::testing::{decoded, png};
use crate::views::output::{OutputImage, Rich};
use crate::window::On;

#[test]
fn a_saved_image_output_is_shown_in_place_of_its_text_and_written_back_as_it_was_read() {
    let output = serde_json::json!({
        "output_type": "display_data",
        "data": {"image/png": "iVBORw0K\nGgo=\n", "text/plain": ["<Figure size 640x480>"]},
        "metadata": {"needs_background": "light"},
    });
    let cell = serde_json::json!({
        "cell_type": "code", "execution_count": 3, "metadata": {}, "outputs": [output.clone()],
        "source": ["plot()"],
    });
    let saved = saved::read_notebook(&ipynb(json!([cell])));
    let parts = saved.records[0].parts.clone();
    let execution = session::Execution::restored((3, 0, 0), (RunState::Passed, None), parts);
    assert!(execution.output.text.is_empty(), "{:?}", execution.output.text);
    let Some(Rich::Image(image)) = execution.output.rich.first() else { panic!("an image") };
    assert_eq!((image.source)(), "data:image/png;base64,iVBORw0KGgo=");
    let written = saved::record(&execution, "plot()", Path::new("/")).json();
    assert_eq!(written["outputs"], serde_json::json!([output]));
}

#[test]
fn a_retina_image_is_drawn_at_the_width_that_its_metadata_gives() {
    let output = serde_json::json!({
        "output_type": "display_data", "data": {"image/png": "iVBORw0KGgo="},
        "metadata": {"image/png": {"width": 320, "height": 240}},
    });
    assert_eq!(
        OutputImage::from_output(&std::sync::Arc::new(output), 0).unwrap().width,
        Some(320.0)
    );
    let plain =
        serde_json::json!({"output_type": "display_data", "data": {"image/png": "iVBORw0KGgo="}});
    assert_eq!(OutputImage::from_output(&std::sync::Arc::new(plain), 0).unwrap().width, None);
}

/// The images that the run of `notebook` showed under the cells of `doc`.
fn shown_images(notebook: &NotebookSessions, doc: &Doc) -> Vec<(usize, String, usize)> {
    let Some(overlay) = notebook.overlay(doc, doc.cells()) else { return Vec::new() };
    let printed = overlay.printed.into_iter().enumerate();
    let images = printed.filter_map(|(k, output)| Some((k, output?)));
    let each = |(k, o): (usize, std::sync::Arc<crate::features::notebook::Output>)| {
        let image = |rich: &Rich| match rich {
            Rich::Image(i) => Some((k, (i.source)(), i.at)),
            _ => None,
        };
        o.rich.iter().filter_map(image).collect::<Vec<_>>()
    };
    images.flat_map(each).collect()
}

/// Measures the first image that `shot` draws from a texture of its own.
fn image_rect(shot: &Screenshot) -> egui::Rect {
    let mesh = |clipped: &egui::epaint::ClippedShape| match &clipped.shape {
        egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
            Some(mesh.calc_bounds())
        }
        _ => None,
    };
    shot.shapes.iter().find_map(mesh).unwrap()
}

/// Encodes the PNG `bytes` as the `data:` address of an output's image.
fn png_source(bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", in_base64(bytes))
}

/// Encodes `bytes` in base64.
fn in_base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Writes the output that a Jupyter notebook saves for a PNG of `width` by `height`.
fn saved_figure(width: u32, height: u32) -> serde_json::Value {
    json!({"output_type": "display_data", "metadata": {},
        "data": {"image/png": in_base64(&png(width, height)), "text/plain": ["<Figure>"]}})
}

#[test]
fn a_value_with_a_png_repr_shows_as_an_image_and_one_with_html_shows_its_text() {
    let text = "# %%\nclass Dot:\n    def _repr_png_(self):\n        return open('dot.png', 'rb').read()\nDot()\n\
        # %%\nclass Table:\n    def _repr_html_(self):\n        return '<b>t</b>'\n    def __repr__(self):\n        return 'Table'\nTable()\n";
    let root = folder("notebook-repr", &[("n.py", text)]);
    std::fs::write(root.join("dot.png"), png(4, 2)).unwrap();
    let (notebook, doc) = run(&root, text);
    assert_eq!(shown_images(&notebook, &doc), [(0, png_source(&png(4, 2)), 0)]);
    assert_eq!(printed(&notebook, &doc), [(0, String::new()), (1, "Table".to_string())]);
}

#[test]
fn pyplot_shows_a_figure_where_show_is_called_and_the_figures_left_open_when_the_cell_ends() {
    let pyplot = "from matplotlib.figure import Figure\nfrom matplotlib._pylab_helpers import Gcf, Manager\n\
        def figure(name):\n    f = Figure(open(name, 'rb').read())\n    Gcf.managers.append(Manager(f.canvas))\n    return f\n\
        def close(which):\n    Gcf.managers.clear()\ndef show():\n    print('a window')\n";
    let figure = "class Figure:\n    def __init__(self, png):\n        self.axes, self.lines, self.dpi = [1], [], 72\n\
        \x20       self.canvas = Canvas(self, png)\n    def get_facecolor(self):\n        return 'white'\n\
        \x20   get_edgecolor = get_facecolor\n\
        class Canvas:\n    def __init__(self, figure, png):\n        self.figure, self.png = figure, png\n\
        \x20   def print_figure(self, buffer, **kwargs):\n        buffer.write(self.png)\n";
    let helpers = "class Manager:\n    def __init__(self, canvas):\n        self.canvas = canvas\n\
        class Gcf:\n    managers = []\n    @classmethod\n    def get_all_fig_managers(cls):\n        return list(cls.managers)\n";
    let text = "# %%\nimport matplotlib.pyplot as plt\nplt.figure('a.png')\nplt.show()\nprint('between')\nplt.figure('b.png')\nNone\n";
    let files = [
        ("n.py", text),
        ("matplotlib/__init__.py", "rcParams = {'backend': 'agg'}\n"),
        ("matplotlib/figure.py", figure),
        ("matplotlib/_pylab_helpers.py", helpers),
        ("matplotlib/pyplot.py", pyplot),
    ];
    let root = folder("notebook-pyplot", &files);
    std::fs::write(root.join("a.png"), png(2, 2)).unwrap();
    std::fs::write(root.join("b.png"), png(3, 1)).unwrap();
    let (notebook, doc) = run(&root, text);
    assert_eq!(printed(&notebook, &doc), [(0, "between".to_string())]);
    let images = [(0, png_source(&png(2, 2)), 0), (0, png_source(&png(3, 1)), "between".len())];
    assert_eq!(shown_images(&notebook, &doc), images);
}

#[test]
fn a_notebook_shows_the_image_that_a_cell_saved_under_its_code() {
    let notebook = ipynb(json!([saved_cell("plot()", &[saved_figure(40, 20)])]));
    let (screen, mut app) = opened_in("plots", &[("plots.ipynb", &notebook)], "plots.ipynb");
    draw_until(&screen, &mut app, |shot| image_sizes(shot) == [egui::vec2(40.0, 20.0)]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!shot.has("<Figure>"), "the image stands for its text");
}

#[test]
fn a_notebook_shown_as_its_source_shows_the_image_that_a_cell_saved() {
    let notebook = ipynb(json!([saved_cell("plot()", &[saved_figure(40, 20)])]));
    let (screen, mut app) = opened_in("source-plots", &[("plots.ipynb", &notebook)], "plots.ipynb");
    app.run_command(&screen.ctx, crate::window::Command::ShowCode, On::Shown);
    draw_until(&screen, &mut app, |shot| image_sizes(shot) == [egui::vec2(40.0, 20.0)]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!shot.has("An image that could not be decoded"));
}

#[test]
fn an_output_that_is_only_an_image_has_a_close_key_beside_it_that_clears_it() {
    let notebook = ipynb(json!([saved_cell("flow", &[saved_figure(40, 20)])]));
    let (screen, mut app) = opened_in("only-image", &[("flow.ipynb", &notebook)], "flow.ipynb");
    draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let image = image_rect(&shot);
    let close = (shot.texts.iter())
        .find(|p| {
            p.text == ui::icon::X
                && p.rect.left() > image.right()
                && p.rect.top() >= image.top() - 8.0
        })
        .map(|p| p.rect)
        .expect("a close key beside the image");
    assert!(
        close.bottom() <= image.top() + 40.0,
        "the key is at the image's top: {close:?} {image:?}"
    );
    frames(&screen, &mut app, ui::testing::click_frames(close.center()).to_vec());
    draw_until(&screen, &mut app, |shot| image_sizes(shot).is_empty());
}

#[test]
fn a_cell_of_many_figures_decodes_only_those_in_view_and_keeps_the_room_of_the_others() {
    let figures = vec![saved_figure(300, 200); 30];
    let notebook = ipynb(json!([saved_cell("plots()", &figures)]));
    let (screen, mut app) = opened_in("many-figures", &[("plots.ipynb", &notebook)], "plots.ipynb");
    draw_until(&screen, &mut app, |shot| !image_sizes(shot).is_empty());
    frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
    let decoded_count = decoded(&mut app, "plots.ipynb");
    assert!(decoded_count > 0 && decoded_count < 30, "{decoded_count} of 30 decoded");
}

#[test]
fn an_output_image_has_the_size_that_the_head_of_its_bytes_gives_even_split_into_lines() {
    let encoded = in_base64(&png(40, 20));
    let (head, tail) = encoded.split_at(10);
    for value in [json!(encoded), json!([format!("{head}\n"), tail])] {
        let output = std::sync::Arc::new(
            json!({"output_type": "display_data", "data": {"image/png": value}}),
        );
        let image = OutputImage::from_output(&output, 0).unwrap();
        assert_eq!(image.pixels, Some(egui::vec2(40.0, 20.0)));
        assert_eq!((image.source)(), format!("data:image/png;base64,{encoded}"));
    }
}

#[test]
fn a_cells_text_and_images_show_in_the_order_that_it_printed_and_showed_them() {
    let line = |text: &str| saved_lines(&[format!("{text}\n")]);
    let outputs = [line("before the plot"), saved_figure(40, 20), line("after the plot")];
    let notebook = ipynb(json!([saved_cell("plots()", &outputs)]));
    let (screen, mut app) = opened_in("ordered", &[("plots.ipynb", &notebook)], "plots.ipynb");
    draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let image = image_rect(&shot);
    let (before, after) = (shot.find("before the plot").rect, shot.find("after the plot").rect);
    assert!(
        before.bottom() <= image.top() && image.bottom() <= after.top(),
        "{before:?} {image:?} {after:?}"
    );
    let closes = shot.texts.iter().filter(|p| p.text == ui::icon::X && p.rect.top() > 60.0).count();
    assert_eq!(closes, 1, "the output has one close key");
}
