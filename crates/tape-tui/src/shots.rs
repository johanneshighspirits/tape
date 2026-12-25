//! Screens for the README's pictures (`scripts/screenshots.py`): the real
//! drawing code with a made-up song, saved cell by cell so the script can
//! color them like a terminal theme. Not run with the other tests.

use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Modifier;
use tape_core::{Command, Deck, MonitorMode, NUM_TRACKS, TransportState};
use tape_engine::EngineInfo;

use crate::app::{App, Focus, ShareView, Shared, SongView};

const RATE: u64 = 48_000;

/// Draw a screen and save it as `$TEJP_SHOTS/<name>.json`: rows of
/// [text, foreground, background, modifiers] cells.
pub fn save(name: &str, width: u16, height: u16, draw: impl FnOnce(&mut Frame)) {
    let dir = std::env::var_os("TEJP_SHOTS").expect("TEJP_SHOTS: the folder to save in");
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    term.draw(draw).unwrap();
    let buf = term.backend().buffer();
    let rows: Vec<Vec<_>> = (0..height)
        .map(|y| {
            (0..width)
                .map(|x| {
                    let c = &buf[(x, y)];
                    let on = |m| c.modifier.contains(m);
                    let mods = [(Modifier::BOLD, 'b'), (Modifier::DIM, 'd'), (Modifier::REVERSED, 'r')];
                    let mods: String = mods.into_iter().filter(|&(m, _)| on(m)).map(|(_, c)| c).collect();
                    (c.symbol().to_string(), c.fg.to_string(), c.bg.to_string(), mods)
                })
                .collect()
        })
        .collect();
    let path = std::path::Path::new(&dir).join(format!("{name}.json"));
    std::fs::write(path, serde_json::to_vec(&rows).unwrap()).unwrap();
}

fn song() -> (Deck, App, EngineInfo) {
    let mut deck = Deck::new(RATE as u32);
    deck.handle(&Command::SetLink { track: 6, on: true });
    for (t, db, pan) in
        [(0, -3.0, 0.0), (1, -4.5, 0.0), (2, -9.0, -0.6), (3, -9.0, 0.6), (4, -2.0, 0.0), (5, -8.0, 0.25)]
    {
        deck.handle(&Command::SetVolume { track: t, db });
        deck.handle(&Command::SetPan { track: t, pan });
    }
    deck.handle(&Command::SetVolume { track: 6, db: -12.0 });
    deck.locates = [Some(RATE * 18), Some(RATE * 52), Some(RATE * 96), None];
    let mut app = App::new();
    for (t, name) in ["Drums", "El.Bass", "GtrL", "GtrR", "LdVox", "BkVox", "Keys"].iter().enumerate() {
        app.names[t] = name.to_string();
    }
    app.song = SongView { length: RATE * 222 + 4_800, start: Some(RATE * 2), end: None };
    let info = EngineInfo {
        project_name: "first-takes".into(),
        project_dir: "first-takes".into(),
        sample_rate: RATE as u32,
        buffer_frames: 128,
        input_name: "MOTU 8pre".into(),
        output_name: "MOTU 8pre".into(),
        input_channels: 8,
        latency_frames: 380,
        computer_input: None,
    };
    (deck, app, info)
}

#[test]
#[ignore = "makes the README's pictures: scripts/screenshots.py"]
fn readme_screens() {
    // Recording the lead vocal over the tracks before it.
    let (mut deck, mut app, info) = song();
    deck.handle(&Command::SetArm { track: 4, armed: true });
    deck.handle(&Command::SetMonitor(MonitorMode::On));
    deck.state = TransportState::Recording;
    deck.position = RATE * 63 + 28_800;
    deck.play_start = Some(RATE * 52);
    app.selected = 4;
    app.track_levels = [0.55, 0.4, 0.22, 0.2, 0.35, 0.0, 0.16, 0.14];
    app.master_levels = [0.6, 0.56];
    app.input_levels[4] = 0.35;
    app.input_avg[4] = 0.12;
    let mut recording = [false; NUM_TRACKS];
    recording[4] = true;
    let snap = deck.snapshot(true, recording);
    save("recording", 100, 46, |f| crate::ui::draw(f, &app, &snap, &info, None));

    // Mixing: everything plays, the keys are in the mixer.
    let (mut deck, mut app, info) = song();
    deck.handle(&Command::SetMute { track: 5, on: true });
    deck.state = TransportState::Playing;
    deck.position = RATE * 104 + 11_000;
    deck.play_start = Some(RATE * 96);
    app.focus = Focus::Mixer;
    app.selected = 2;
    app.track_levels = [0.7, 0.5, 0.3, 0.26, 0.45, 0.0, 0.2, 0.18];
    app.master_levels = [0.75, 0.7];
    let snap = deck.snapshot(true, [false; NUM_TRACKS]);
    save("mixing", 100, 46, |f| crate::ui::draw(f, &app, &snap, &info, None));

    // Where a track has audio.
    let (mut deck, mut app, info) = song();
    deck.position = RATE * 71;
    app.selected = 4;
    let s = |a: u64, b: u64| (RATE * a, RATE * b);
    app.audio[0] = (vec![s(2, 222)], 1);
    app.audio[1] = (vec![s(6, 220)], 2);
    app.audio[2] = (vec![s(18, 90), s(110, 216)], 2);
    app.audio[3] = (vec![s(18, 90), s(110, 216)], 2);
    app.audio[4] = (vec![s(20, 50), s(56, 88), s(124, 190)], 5);
    app.audio[5] = (vec![s(56, 88), s(150, 190)], 2);
    app.audio[6] = (vec![s(2, 60), s(96, 222)], 3);
    app.audio[7] = app.audio[6].clone();
    let snap = deck.snapshot(false, [false; NUM_TRACKS]);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &snap, &info);
    save("track", 100, 46, |f| crate::ui::draw(f, &app, &snap, &info, None));

    // Settings.
    let (mut deck, mut app, info) = song();
    let snap = deck.snapshot(false, [false; NUM_TRACKS]);
    app.handle_key(KeyEvent::new(KeyCode::Char(','), KeyModifiers::NONE), &snap, &info);
    save("settings", 100, 46, |f| crate::ui::draw(f, &app, &snap, &info, None));

    // A shared song's links.
    let (_, mut app, _) = song();
    app.share = Some(ShareView::Done {
        link: "https://songs.example.com/s/k3v9q2".into(),
        band: Some("https://songs.example.com/b/the-tapeheads".into()),
        password: "example-password".into(),
        copied: Some(crate::app::Copied::Band),
        mix: None,
        state: Shared::Sent,
        visible: false,
    });
    deck.position = 0;
    let snap = deck.snapshot(false, [false; NUM_TRACKS]);
    save("share", 100, 46, |f| crate::ui::draw(f, &app, &snap, &info, None));
}
