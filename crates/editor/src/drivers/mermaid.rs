//! Mermaid diagrams.

use std::borrow::Cow;

use egui::Color32;

/// Draws the Mermaid diagram `text` in `colors` as SVG.
///
/// The SVG has a fixed size and an opaque ground, so a page of images draws no checkerboard under it.
pub(crate) fn svg(text: &str, colors: &ui::Diagram) -> Result<String, String> {
    // The editor's theme wins over a theme that the diagram names, so a diagram reads on the page in either mode.
    let diagram = mermaid_svg::parse(text).map_err(|why| why.to_string())?;
    let svg = mermaid_svg::render_diagram_with(&diagram, &theme(colors))
        .map_err(|why| why.to_string())?;
    let ground =
        format!(r#"<rect width="100%" height="100%" fill="{}"/>"#, ui::hex_text(colors.ground));
    // The ground goes first inside the root, so every shape of the diagram lies over it.
    let open = svg.find('>').map_or(0, |at| at + 1);
    Ok(format!("{}{ground}{}", &svg[..open], &svg[open..]))
}

/// Converts `colors` to a mermaid-svg theme.
fn theme(colors: &ui::Diagram) -> mermaid_svg::Theme {
    let c = |color: Color32| Cow::Owned(ui::hex_text(color));
    let series: Vec<Cow<'static, str>> = colors.series.iter().map(|&color| c(color)).collect();
    let base = mermaid_svg::Theme::default_theme();
    mermaid_svg::Theme {
        fg: c(colors.text),
        fg_muted: c(colors.muted),
        bg: c(colors.ground),
        actor_fill: c(colors.node),
        actor_stroke: c(colors.border),
        lifeline: c(colors.edge),
        arrow_stroke: c(colors.edge),
        note_fill: c(colors.note),
        note_stroke: c(colors.note_border),
        activation_fill: c(colors.node),
        activation_stroke: c(colors.border),
        frame_label_fill: c(colors.node),
        flow_node_fill: c(colors.node),
        flow_node_stroke: c(colors.border),
        flow_edge_stroke: c(colors.edge),
        flow_label_bg: c(colors.ground),
        flow_cluster_fill: c(colors.group),
        flow_cluster_stroke: c(colors.group_border),
        cscale_palette: Cow::Owned(series.clone()),
        pie_palette: Cow::Owned(series.clone()),
        git_palette: Cow::Owned(series.clone()),
        xychart_palette: Cow::Owned(series),
        pie_stroke: Some(c(colors.ground)),
        quadrant_default_fills: [colors.node, colors.group, colors.node, colors.group].map(c),
        responsive: false,
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diagram_is_drawn_on_the_ground_of_the_theme_in_its_colors() {
        let colors = ui::Theme::dark().diagram();
        let svg = svg("flowchart LR\n    a[Start] --> b[End]", &colors).unwrap();
        let ground =
            format!(r#"<rect width="100%" height="100%" fill="{}"/>"#, ui::hex_text(colors.ground));
        assert!(svg.starts_with("<svg") && svg.contains(&ground), "{svg}");
        assert!(svg.contains(&ui::hex_text(colors.border)), "{svg}");
        assert!(!svg.contains(r#"width="100%" viewBox"#), "a diagram has a fixed size: {svg}");
        let svg = crate::media::images::Svg::parse(&svg, None).unwrap();
        let image = svg.draw(2.0, 4096).unwrap();
        assert!(image.size().x > 0.0 && image.size().y > 0.0);
    }

    #[test]
    fn a_diagram_that_cannot_be_read_says_why() {
        let why = svg("flowchart LR\n    a -->", &ui::Theme::light().diagram()).unwrap_err();
        assert!(!why.is_empty());
    }
}
