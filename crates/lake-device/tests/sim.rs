//! Against the firmware's own request handler: droplet-device builds
//! `offload_sim` with its host tests (`firmware/check.sh`). Set DROPLET_SIM to
//! its path to run; skipped otherwise.
use lake_device::{
    gestures, Client, Colour, Effect, Gesture, Length, Light, PipeTransport, Rule, When,
};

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
        (5, 8, 11, 30, 60, 15)
    );

    let mine = vec![
        Rule {
            gesture: Gesture::Click { count: 1 },
            when: When::Always,
            effects: vec![Effect::Clip],
            light: None,
        },
        Rule {
            gesture: Gesture::Click { count: 2 },
            when: When::Always,
            effects: vec![Effect::Clip, Effect::Start],
            light: Some(Light {
                colour: Colour::Blue,
                blinks: 2,
                length: Length::Short,
            }),
        },
        Rule {
            gesture: Gesture::Hold { tenths: 30 },
            when: When::Always,
            effects: vec![],
            light: Some(Light {
                colour: Colour::Battery,
                blinks: 1,
                length: Length::Glow,
            }),
        },
        Rule {
            gesture: Gesture::Hold { tenths: 15 },
            when: When::Recording,
            effects: vec![Effect::Stop, Effect::PrerollOff],
            light: None,
        },
    ];
    let back = c.set_gestures(55, &mine).unwrap();
    assert_eq!((back.power_off_tenths, &back.rules), (55, &mine));
    assert!(c.set_gestures(40, &mine).is_err()); // a 3 s hold needs power-off past 4.6 s
    assert_eq!(c.gestures().unwrap().rules, mine);
}

#[test]
fn clips_list_read_delete_on_the_firmware_handler() {
    let Some(mut c) = sim() else {
        eprintln!("DROPLET_SIM not set: skipped");
        return;
    };
    let clips = c.clips().unwrap();
    assert_eq!(clips.len(), 5);
    assert!(
        clips.last().unwrap().open,
        "the newest clip is still recording"
    );
    let first = clips[0].clone();
    let mut seen = 0;
    let data = c.read_clip(&first, |n| seen = n).unwrap();
    assert_eq!(data.len() as u32, first.bytes);
    assert_eq!(seen, first.bytes);
    let a = lake_device::split_records(&data);
    assert_eq!(a.used, data.len(), "the whole clip parses");
    assert_eq!(a.left.len(), a.right.len());
    // 20 ms per pair
    assert!((a.left.len() as i64 * 20 - first.duration_ms as i64).abs() <= 40);
    assert!(a.meta.is_some());
    c.delete_clip(&first).unwrap();
    let after = c.clips().unwrap();
    assert_eq!(after.len(), 4);
    assert!(after.iter().all(|k| k.id != first.id));
}

#[test]
fn stamps_boot_clock_and_set_time_on_the_firmware_handler() {
    let Some(mut c) = sim() else {
        eprintln!("DROPLET_SIM not set: skipped");
        return;
    };
    let st = c.status().unwrap();
    // offload_sim: boot 9, the boot clock reads 7 200 000 ms plus its run time
    assert_eq!(st.boot_id, Some(9));
    assert!(st.boot_ms.unwrap() >= 7_200_000 && st.boot_ms.unwrap() < 7_260_000);
    let clips = c.clips().unwrap();
    let boots: Vec<u32> = clips
        .iter()
        .map(|k| {
            c.clip_stamp(k)
                .unwrap()
                .expect("every clip has a stamp")
                .boot_id
        })
        .collect();
    assert_eq!(boots, [7, 7, 7, 8, 9]);
    let s4 = c.clip_stamp(&clips[3]).unwrap().unwrap();
    assert_eq!(s4.boot_ms, 3_600_000);
    assert!(clips[3].time_approx);
    // the stamp is the head of the clip itself
    let data = c.read_clip(&clips[3], |_| {}).unwrap();
    assert_eq!(lake_device::split_records(&data).meta, Some(s4));
    c.set_time(1_800_000_000).unwrap();
    let st = c.status().unwrap();
    assert!(st.unix_now >= 1_800_000_000 && st.unix_now < 1_800_000_010);
    assert!(!st.time_approx);
}
