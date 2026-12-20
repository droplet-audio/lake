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
    assert_eq!(m.power_off_tenths, 40);
    assert_eq!(
        (
            m.max_rules,
            m.max_clicks,
            m.hold_min_tenths,
            m.power_off_min_tenths,
            m.power_off_max_tenths,
            m.countdown_tenths
        ),
        (7, 8, 11, 30, 60, 15)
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
            effects: vec![Effect::Clip, Effect::Start, Effect::Confirm],
        },
        Rule {
            gesture: Gesture::Hold { tenths: 30 },
            when: When::Always,
            effects: vec![Effect::ShowBattery],
        },
        Rule {
            gesture: Gesture::Hold { tenths: 15 },
            when: When::Recording,
            effects: vec![Effect::Stop, Effect::PrerollOff],
        },
    ];
    let back = c.set_gestures(55, &mine).unwrap();
    assert_eq!((back.power_off_tenths, &back.rules), (55, &mine));
    assert!(c.set_gestures(40, &mine).is_err()); // a 3 s hold needs power-off past 4.6 s
    assert_eq!(c.gestures().unwrap().rules, mine);
}
