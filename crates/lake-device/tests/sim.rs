//! Against the firmware's own request handler: droplet-device builds
//! `offload_sim` with its host tests (`firmware/check.sh`). Set DROPLET_SIM to
//! its path to run; skipped otherwise.
use lake_device::{gestures, Client, Effect, Gesture, PipeTransport, Rule, When};

fn sim() -> Option<Client<PipeTransport>> {
    let path = std::env::var("DROPLET_SIM").ok()?;
    Some(Client::new(
        PipeTransport::spawn(&path, &[]).expect("start offload_sim"),
    ))
}

#[test]
fn gesture_map_round_trip_on_the_firmware_handler() {
    let Some(mut c) = sim() else {
        eprintln!("DROPLET_SIM not set: skipped");
        return;
    };
    let hello = c.hello().unwrap();
    assert!(hello.firmware.starts_with("sim"));
    let st = c.status().unwrap();
    assert!(st.preroll_s.is_some());

    let m = c.gestures().unwrap();
    assert_eq!(m.rules, gestures::default_map());
    assert_eq!(
        (
            m.max_rules,
            m.max_clicks,
            m.hold_min_tenths,
            m.hold_max_tenths
        ),
        (8, 8, 11, 24)
    );

    let mine = vec![
        Rule {
            gesture: Gesture::Click { count: 1 },
            when: When::Always,
            effects: vec![Effect::Clip],
        },
        Rule {
            gesture: Gesture::Click { count: 2 },
            when: When::Always,
            effects: vec![Effect::Clip, Effect::Start],
        },
        Rule {
            gesture: Gesture::Hold { tenths: 15 },
            when: When::Recording,
            effects: vec![Effect::Stop, Effect::PrerollOff],
        },
    ];
    let back = c.set_gestures(&mine).unwrap();
    assert_eq!(back.rules, mine);
    assert_eq!(c.gestures().unwrap().rules, mine);
}
