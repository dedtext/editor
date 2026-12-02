use super::copyable;
use crate::fixtures::WINDOW;
use crate::testing::Screen;
use crate::*;
use egui::Ui;

#[test]
fn a_copyables_run_key_gives_back_its_value_and_spins_unpressable_while_it_runs() {
    let screen = Screen::new(WINDOW);
    let draw = |events, running| {
        let mut picked = Vec::new();
        let offer = Offer::Run { value: 7, running };
        let shot = screen.draw(events, |ui| picked.extend(copyable(ui, "get tool", offer)));
        (shot, picked)
    };
    let (shot, _) = draw(Vec::new(), false);
    let (text, key) = (shot.find("get tool").rect, shot.find(icon::PLAY).rect);
    assert!(key.left() > shot.find(icon::COPY).rect.right(), "{text:?} {key:?}");
    let picked: Vec<_> =
        testing::click_frames(key.center()).into_iter().flat_map(|e| draw(e, false).1).collect();
    assert_eq!(picked, [7]);
    let (shot, _) = draw(Vec::new(), true);
    assert!(!shot.has(icon::PLAY) && shot.has(icon::COPY), "{shot:?}");
    assert!(screen.ctx.has_requested_repaint(), "the ring turns");
    let picked: Vec<_> =
        testing::click_frames(key.center()).into_iter().flat_map(|e| draw(e, true).1).collect();
    assert!(picked.is_empty(), "{picked:?}");
}

#[test]
fn a_copyable_address_opens_in_the_browser_from_its_link_key() {
    let screen = Screen::new(WINDOW);
    let address = "https://example.com/guide";
    let add = |ui: &mut Ui| _ = copyable::<()>(ui, address, Offer::Open);
    let key = screen.draw(Vec::new(), add).find(icon::ARROW_SQUARE_OUT).rect.center();
    let opened: Vec<_> = (testing::click_frames(key).into_iter())
        .flat_map(|events| screen.output(events, add).commands)
        .filter_map(|command| match command {
            egui::OutputCommand::OpenUrl(open) => Some(open.url),
            _ => None,
        })
        .collect();
    assert_eq!(opened, [address]);
}
