use std::collections::BTreeMap;
use std::io::Write;

use super::Pdf;

/// Writes a file of `objects` and a cross-reference table.
///
/// The objects are numbered from 1, and `trailer` has the entries of the trailer after `/Size`.
pub(crate) fn table_file(objects: &[&str], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (at, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", at + 1).as_bytes());
    }
    let start = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let size = objects.len() + 1;
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} {trailer} >>\nstartxref\n{start}\n%%EOF\n").as_bytes(),
    );
    out
}

pub(crate) const PAGES: [&str; 4] = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Rotate 90 /MediaBox [0 0 612 792] >>",
    "<< /Type /Page /Parent 2 0 R /Contents (a \\) b) >>",
    "<< /Type /Page /Parent 2 0 R /Rotate 270 >>",
];

pub(crate) fn rotations(bytes: &[u8]) -> Vec<i64> {
    Pdf::read(bytes).unwrap().pages.iter().map(|page| page.rotate).collect()
}

fn turns(pairs: &[(u32, u8)]) -> BTreeMap<u32, u8> {
    pairs.iter().copied().collect()
}

#[test]
fn pages_inherit_the_turn_of_their_node_and_a_page_s_own_turn_stands_over_it() {
    let file = table_file(&PAGES, "/Root 1 0 R");
    assert_eq!(rotations(&file), [90, 270]);
}

#[test]
fn a_turn_is_appended_after_the_file_s_own_bytes_which_stay_as_they_were() {
    let file = table_file(&PAGES, "/Root 1 0 R /ID [<01> <02>]");
    let turned = Pdf::read(&file).unwrap().updated(&turns(&[(0, 1), (1, 3)]), &[]).unwrap();
    assert!(turned.starts_with(&file));
    assert_eq!(rotations(&turned), [180, 180]);
    let update = String::from_utf8_lossy(&turned[file.len()..]).into_owned();
    assert!(update.contains("/Contents (a \\) b)"), "{update}");
    assert!(update.contains("/ID [<01> <02>]") && update.contains("/Prev "), "{update}");
}

#[test]
fn a_file_turned_twice_has_two_updates_and_the_second_turns_from_the_first() {
    let file = table_file(&PAGES, "/Root 1 0 R");
    let once = Pdf::read(&file).unwrap().updated(&turns(&[(1, 1)]), &[]).unwrap();
    let twice = Pdf::read(&once).unwrap().updated(&turns(&[(1, 1), (0, 2)]), &[]).unwrap();
    assert!(twice.starts_with(&once));
    assert_eq!(rotations(&twice), [270, 90]);
    assert_eq!(String::from_utf8_lossy(&twice).matches("%%EOF").count(), 3);
}

#[test]
fn an_encrypted_file_is_refused() {
    let file = table_file(&PAGES, "/Root 1 0 R /Encrypt << /Filter /Standard >>");
    assert_eq!(Pdf::read(&file).err().as_deref(), Some("it is encrypted"));
}

#[test]
fn a_file_without_its_cross_reference_section_is_refused() {
    let file = table_file(&PAGES, "/Root 1 0 R");
    let at = file.len() - 20;
    let broken = [&file[..at], b"startxref\n9\n%%EOF\n"].concat();
    assert!(Pdf::read(&broken).is_err());
}

fn deflated(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// Encodes rows of `columns` bytes with PNG's Up predictor.
fn predicted_up(data: &[u8], columns: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut above = vec![0u8; columns];
    for row in data.chunks(columns) {
        out.push(2);
        out.extend(row.iter().zip(&above).map(|(byte, up)| byte.wrapping_sub(*up)));
        above = row.to_vec();
    }
    out
}

/// Writes the pages of [`PAGES`] in a compressed object stream.
///
/// A compressed cross-reference stream lists the objects.
fn stream_file() -> Vec<u8> {
    let mut out = b"%PDF-1.5\n".to_vec();
    let (mut header, mut body) = (String::new(), String::new());
    for (at, object) in PAGES.iter().enumerate() {
        header.push_str(&format!("{} {} ", at + 1, body.len()));
        body.push_str(object);
        body.push('\n');
    }
    let objects = deflated(format!("{header}{body}").as_bytes());
    let stream_at = out.len();
    out.extend_from_slice(
        format!(
            "5 0 obj\n<< /Type /ObjStm /N 4 /First {} /Filter /FlateDecode /Length {} >>\nstream\n",
            header.len(),
            objects.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&objects);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let xref_at = out.len();
    let mut rows = vec![0, 0, 0, 0xff, 0xff];
    for index in 0..4u8 {
        rows.extend([2, 0, 5, 0, index]);
    }
    rows.extend([1, (stream_at >> 8) as u8, stream_at as u8, 0, 0]);
    rows.extend([1, (xref_at >> 8) as u8, xref_at as u8, 0, 0]);
    let rows = deflated(&predicted_up(&rows, 5));
    out.extend_from_slice(
        format!(
            "6 0 obj\n<< /Type /XRef /Size 7 /W [1 2 2] /Root 1 0 R /Filter /FlateDecode \
             /DecodeParms << /Predictor 12 /Columns 5 >> /Length {} >>\nstream\n",
            rows.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    out
}

#[test]
fn pages_in_a_compressed_object_stream_are_read_and_turned_with_a_cross_reference_stream() {
    let file = stream_file();
    assert_eq!(rotations(&file), [90, 270]);
    let turned = Pdf::read(&file).unwrap().updated(&turns(&[(0, 3)]), &[]).unwrap();
    let update = String::from_utf8_lossy(&turned[file.len()..]).into_owned();
    assert!(update.contains("/Type /XRef") && !update.contains("\nxref"), "{update}");
    assert_eq!(rotations(&turned), [0, 270]);
    let again = Pdf::read(&turned).unwrap().updated(&turns(&[(1, 2)]), &[]).unwrap();
    assert_eq!(rotations(&again), [0, 90]);
}

#[test]
fn a_turn_of_a_page_past_the_last_is_refused() {
    let file = table_file(&PAGES, "/Root 1 0 R");
    assert!(Pdf::read(&file).unwrap().updated(&turns(&[(2, 1)]), &[]).is_err());
}

/// Lists the kind of each annotation of the page at `index`, in order.
pub(crate) fn annotations(bytes: &[u8], index: usize) -> Vec<String> {
    use super::object::{Object, get};
    let pdf = Pdf::read(bytes).unwrap();
    let annots = get(&pdf.pages[index].dict, b"Annots").map(|a| pdf.resolved(a).unwrap());
    let Some(Object::Array(items)) = annots else { return Vec::new() };
    let kind = |item: &Object| {
        let annotation = pdf.resolved(item).unwrap();
        let subtype = get(annotation.dict().unwrap(), b"Subtype").cloned();
        let Some(Object::Name(name)) = subtype else { panic!("{annotation:?}") };
        String::from_utf8(name).unwrap()
    };
    items.iter().map(kind).collect()
}

pub(crate) fn mark(shape: ui::sketch::Shape) -> ui::sketch::Mark {
    ui::sketch::Mark { shape, style: ui::sketch::Style::default() }
}

fn line() -> ui::sketch::Mark {
    mark(ui::sketch::Shape::Arrow(egui::pos2(10.0, 10.0), egui::pos2(200.0, 300.0)))
}

fn oval() -> ui::sketch::Mark {
    let rect = egui::Rect::from_min_max(egui::pos2(50.0, 60.0), egui::pos2(150.0, 120.0));
    let mut oval = mark(ui::sketch::Shape::Oval(rect));
    oval.style.fill = Some(ui::sketch::COLORS[2]);
    oval
}

#[test]
fn marks_become_annotations_of_their_page_with_an_appearance_and_a_turn_goes_in_the_same_update() {
    let file = table_file(&PAGES, "/Root 1 0 R");
    let marks = [(1, line()), (1, oval())];
    let marked = Pdf::read(&file).unwrap().updated(&turns(&[(1, 1)]), &marks).unwrap();
    assert!(marked.starts_with(&file));
    assert_eq!(annotations(&marked, 1), ["Line", "Circle"]);
    assert!(annotations(&marked, 0).is_empty());
    assert_eq!(rotations(&marked), [90, 0]);
    let update = String::from_utf8_lossy(&marked[file.len()..]).into_owned();
    assert!(update.contains("/LE [/None /OpenArrow]") && update.contains("/IC [1 0.773 0.239]"));
    assert!(update.contains("/Subtype /Form"), "{update}");
    let again = Pdf::read(&marked).unwrap().updated(&turns(&[]), &[(1, line())]).unwrap();
    assert_eq!(annotations(&again, 1), ["Line", "Circle", "Line"]);
}

#[test]
fn a_mark_on_a_page_whose_annotations_are_their_own_object_rewrites_only_that_array() {
    let mut objects = PAGES.to_vec();
    objects[2] = "<< /Type /Page /Parent 2 0 R /Annots 5 0 R >>";
    objects.push("[]");
    let file = table_file(&objects, "/Root 1 0 R");
    let marked = Pdf::read(&file).unwrap().updated(&turns(&[]), &[(0, oval())]).unwrap();
    assert_eq!(annotations(&marked, 0), ["Circle"]);
    let update = String::from_utf8_lossy(&marked[file.len()..]).into_owned();
    assert!(update.contains("5 0 obj\n[6 0 R]") && !update.contains("3 0 obj"), "{update}");
}

#[test]
fn marks_on_a_file_with_a_cross_reference_stream_are_listed_in_a_stream_after_the_new_objects() {
    let file = stream_file();
    let marked = Pdf::read(&file).unwrap().updated(&turns(&[]), &[(0, line())]).unwrap();
    assert_eq!(annotations(&marked, 0), ["Line"]);
    let update = String::from_utf8_lossy(&marked[file.len()..]).into_owned();
    assert!(update.contains("/Index [3 1 8 1 7 1 9 1]"), "{update}");
}

#[test]
fn a_startxref_past_the_end_of_the_file_is_refused() {
    for at in ["99999", "18446744073709551615"] {
        let file = format!("%PDF-1.4\nstartxref\n{at}\n%%EOF\n");
        assert!(Pdf::read(file.as_bytes()).is_err());
    }
}

#[test]
fn predictor_columns_past_the_data_read_the_one_short_row() {
    assert_eq!(super::unpredicted(&[2, 7, 8], i64::MAX as usize).unwrap(), [7, 8]);
}
