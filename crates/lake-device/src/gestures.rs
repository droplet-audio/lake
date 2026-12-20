//! The Droplet's button gesture map: what clicks and holds do, and how long a
//! hold switches it off.
//!
//! Mirrors the firmware's `gesture_map.h` (droplet-device, `firmware/droplet`),
//! format 2, sixteen bytes:
//!
//! ```text
//! byte 0   power-off hold, n x 100 ms, 30..=60 (mandatory; the countdown starts 1.5 s before)
//! byte 1   0
//! then up to 7 rules of two bytes:
//! trigger  bit 7     kind: 0 clicks, 1 hold
//!          bits 6-5  when: 0 always, 1 only when not recording, 2 only while recording
//!          bits 4-0  clicks 1..=8, or hold of at least n x 100 ms, 11 up to one step
//!                    below the countdown (and at most 31)
//! actions  bit 0 clip; bits 2-1 recording (1 start, 2 stop, 3 start/stop);
//!          bits 4-3 preroll (1 on, 2 off, 3 on/off); bit 5 confirm blink; bit 6 show battery
//! ```
use serde::{Deserialize, Serialize};

pub const FORMAT: u8 = 2;
pub const MAP_BYTES: usize = 16;
const HDR: usize = 2;
pub const MAX_RULES: usize = (MAP_BYTES - HDR) / 2;
pub const MAX_CLICKS: u8 = 8;
pub const HOLD_MIN_TENTHS: u8 = 11;
pub const POWER_OFF_MIN_TENTHS: u8 = 30;
pub const POWER_OFF_MAX_TENTHS: u8 = 60;
pub const POWER_OFF_DEFAULT_TENTHS: u8 = 40;
/// The red countdown starts this long before power-off; holds stay below it.
pub const COUNTDOWN_TENTHS: u8 = 15;
/// Rule index of a [`MapError`] about the power-off hold.
pub const POWER_OFF_RULE: usize = usize::MAX;

const KIND_HOLD: u8 = 0x80;
const WHEN_SHIFT: u8 = 5;
const N_MASK: u8 = 0x1F;

/// Longest hold threshold a rule may use with this power-off hold.
pub fn hold_max_tenths(power_off_tenths: u8) -> u8 {
    power_off_tenths
        .saturating_sub(COUNTDOWN_TENTHS + 1)
        .min(N_MASK)
}

/// What the wearer does with the button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Gesture {
    /// `count` clicks in a row (each under 1 s, less than 0.4 s apart).
    Click { count: u8 },
    /// Held, then let go after at least `tenths` x 0.1 s (and before the countdown).
    Hold { tenths: u8 },
}

/// When the rule applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Always,
    /// Only when not recording.
    Idle,
    /// Only while recording.
    Recording,
}

/// One effect block. Several make up a rule's actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Save the preroll (the last N seconds) as a clip.
    Clip,
    /// Start recording; the recording begins with the preroll.
    Start,
    Stop,
    /// Start if idle, stop if recording.
    Toggle,
    PrerollOn,
    PrerollOff,
    PrerollToggle,
    /// One quick blink in the battery colour.
    Confirm,
    /// The battery colour for about a second.
    ShowBattery,
}

impl Effect {
    pub const ALL: [Effect; 9] = [
        Effect::Clip,
        Effect::Start,
        Effect::Stop,
        Effect::Toggle,
        Effect::PrerollOn,
        Effect::PrerollOff,
        Effect::PrerollToggle,
        Effect::Confirm,
        Effect::ShowBattery,
    ];

    /// The bits this effect sets in the actions byte.
    pub fn bits(self) -> u8 {
        match self {
            Effect::Clip => 0x01,
            Effect::Start => 1 << 1,
            Effect::Stop => 2 << 1,
            Effect::Toggle => 3 << 1,
            Effect::PrerollOn => 1 << 3,
            Effect::PrerollOff => 2 << 3,
            Effect::PrerollToggle => 3 << 3,
            Effect::Confirm => 0x20,
            Effect::ShowBattery => 0x40,
        }
    }

    fn from_actions(act: u8) -> Vec<Effect> {
        let mut v = Vec::new();
        if act & 0x01 != 0 {
            v.push(Effect::Clip);
        }
        match (act >> 1) & 3 {
            1 => v.push(Effect::Start),
            2 => v.push(Effect::Stop),
            3 => v.push(Effect::Toggle),
            _ => {}
        }
        match (act >> 3) & 3 {
            1 => v.push(Effect::PrerollOn),
            2 => v.push(Effect::PrerollOff),
            3 => v.push(Effect::PrerollToggle),
            _ => {}
        }
        if act & 0x20 != 0 {
            v.push(Effect::Confirm);
        }
        if act & 0x40 != 0 {
            v.push(Effect::ShowBattery);
        }
        v
    }

    fn is_recording(self) -> bool {
        matches!(self, Effect::Start | Effect::Stop | Effect::Toggle)
    }

    fn is_preroll(self) -> bool {
        matches!(
            self,
            Effect::PrerollOn | Effect::PrerollOff | Effect::PrerollToggle
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub gesture: Gesture,
    #[serde(default)]
    pub when: When,
    pub effects: Vec<Effect>,
}

/// Why a map can't go to the device. `rule` is the index of the offending rule,
/// or [`POWER_OFF_RULE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapError {
    pub rule: usize,
    pub message: String,
}

impl std::fmt::Display for MapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.rule == POWER_OFF_RULE {
            f.write_str(&self.message)
        } else {
            write!(f, "rule {}: {}", self.rule + 1, self.message)
        }
    }
}

impl std::error::Error for MapError {}

fn bad(rule: usize, message: impl Into<String>) -> MapError {
    MapError {
        rule,
        message: message.into(),
    }
}

fn describe(g: Gesture) -> String {
    match g {
        Gesture::Click { count: 1 } => "a single click".into(),
        Gesture::Click { count: 2 } => "a double click".into(),
        Gesture::Click { count } => format!("{count} clicks"),
        Gesture::Hold { tenths } => format!("a hold of {}.{} s", tenths / 10, tenths % 10),
    }
}

fn overlaps(a: When, b: When) -> bool {
    a == When::Always || b == When::Always || a == b
}

/// Checks a map against the firmware's rules (`gmap_validate`).
pub fn validate(power_off_tenths: u8, rules: &[Rule]) -> Result<(), MapError> {
    if !(POWER_OFF_MIN_TENTHS..=POWER_OFF_MAX_TENTHS).contains(&power_off_tenths) {
        return Err(bad(
            POWER_OFF_RULE,
            "switching off takes a hold of 3 to 6 s",
        ));
    }
    let hold_max = hold_max_tenths(power_off_tenths);
    if rules.len() > MAX_RULES {
        return Err(bad(
            MAX_RULES,
            format!("a Droplet holds at most {MAX_RULES} rules"),
        ));
    }
    for (i, r) in rules.iter().enumerate() {
        match r.gesture {
            Gesture::Click { count } if !(1..=MAX_CLICKS).contains(&count) => {
                return Err(bad(i, format!("clicks go from 1 to {MAX_CLICKS}")));
            }
            Gesture::Hold { tenths } if !(HOLD_MIN_TENTHS..=hold_max).contains(&tenths) => {
                return Err(bad(
                    i,
                    format!(
                        "a hold is 1.1 to {}.{} s (after that the Droplet counts down to off)",
                        hold_max / 10,
                        hold_max % 10
                    ),
                ));
            }
            _ => {}
        }
        if r.effects.is_empty() {
            return Err(bad(i, "add at least one effect"));
        }
        for (k, e) in r.effects.iter().enumerate() {
            if r.effects[..k].contains(e) {
                return Err(bad(i, "the same effect twice"));
            }
        }
        if r.effects.iter().filter(|e| e.is_recording()).count() > 1 {
            return Err(bad(i, "pick one of start, stop, or start/stop"));
        }
        if r.effects.iter().filter(|e| e.is_preroll()).count() > 1 {
            return Err(bad(i, "pick one preroll effect"));
        }
        if r.effects.contains(&Effect::Clip)
            && (r.effects.contains(&Effect::Stop) || r.effects.contains(&Effect::Toggle))
        {
            return Err(bad(
                i,
                "clip goes alone or with start recording (clip and keep recording)",
            ));
        }
        for (j, o) in rules[..i].iter().enumerate() {
            if o.gesture == r.gesture && overlaps(o.when, r.when) {
                return Err(bad(
                    i,
                    format!("{} is already used by rule {}", describe(r.gesture), j + 1),
                ));
            }
        }
    }
    Ok(())
}

fn when_code(w: When) -> u8 {
    match w {
        When::Always => 0,
        When::Idle => 1,
        When::Recording => 2,
    }
}

/// Packs a valid map into the 16 bytes the device stores.
pub fn encode(power_off_tenths: u8, rules: &[Rule]) -> Result<[u8; MAP_BYTES], MapError> {
    validate(power_off_tenths, rules)?;
    let mut out = [0u8; MAP_BYTES];
    out[0] = power_off_tenths;
    for (i, r) in rules.iter().enumerate() {
        let (kind, n) = match r.gesture {
            Gesture::Click { count } => (0, count),
            Gesture::Hold { tenths } => (KIND_HOLD, tenths),
        };
        out[HDR + 2 * i] = kind | when_code(r.when) << WHEN_SHIFT | n;
        out[HDR + 2 * i + 1] = r.effects.iter().fold(0, |a, e| a | e.bits());
    }
    Ok(out)
}

/// Unpacks the device's 16 bytes into (power-off hold, rules). Effects come out
/// in the order the device runs them.
pub fn decode(bytes: &[u8]) -> Result<(u8, Vec<Rule>), MapError> {
    if bytes.len() < MAP_BYTES {
        return Err(bad(POWER_OFF_RULE, "short map from the device"));
    }
    let mut rules = Vec::new();
    for (i, pair) in bytes[HDR..MAP_BYTES].chunks_exact(2).enumerate() {
        let (trig, act) = (pair[0], pair[1]);
        if trig == 0 {
            break;
        }
        let n = trig & N_MASK;
        let gesture = if trig & KIND_HOLD != 0 {
            Gesture::Hold { tenths: n }
        } else {
            Gesture::Click { count: n }
        };
        let when = match (trig >> WHEN_SHIFT) & 3 {
            0 => When::Always,
            1 => When::Idle,
            2 => When::Recording,
            _ => return Err(bad(i, "unknown condition from the device")),
        };
        if act & 0x80 != 0 {
            return Err(bad(i, "unknown effect from the device (newer firmware?)"));
        }
        rules.push(Rule {
            gesture,
            when,
            effects: Effect::from_actions(act),
        });
    }
    validate(bytes[0], &rules)?;
    Ok((bytes[0], rules))
}

/// Today's firmware behaviour, the map a Droplet ships with (power-off at 4 s).
pub fn default_map() -> Vec<Rule> {
    vec![
        Rule {
            gesture: Gesture::Click { count: 1 },
            when: When::Always,
            effects: vec![Effect::Toggle],
        },
        Rule {
            gesture: Gesture::Click { count: 2 },
            when: When::Idle,
            effects: vec![Effect::Clip],
        },
        Rule {
            gesture: Gesture::Click { count: 2 },
            when: When::Recording,
            effects: vec![Effect::Stop],
        },
        Rule {
            gesture: Gesture::Hold { tenths: 12 },
            when: When::Always,
            effects: vec![Effect::PrerollToggle],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(count: u8, when: When, effects: &[Effect]) -> Rule {
        Rule {
            gesture: Gesture::Click { count },
            when,
            effects: effects.to_vec(),
        }
    }

    fn hold(tenths: u8, effects: &[Effect]) -> Rule {
        Rule {
            gesture: Gesture::Hold { tenths },
            when: When::Always,
            effects: effects.to_vec(),
        }
    }

    #[test]
    fn default_matches_firmware_bytes() {
        // GMAP_DEFAULT in firmware/droplet/include/gesture_map.h
        let b = encode(POWER_OFF_DEFAULT_TENTHS, &default_map()).unwrap();
        assert_eq!(
            &b[..10],
            &[40, 0, 0x01, 0x06, 0x22, 0x01, 0x42, 0x04, 0x8C, 0x18]
        );
        assert!(b[10..].iter().all(|&x| x == 0));
        assert_eq!(decode(&b).unwrap(), (40, default_map()));
    }

    #[test]
    fn users_example_round_trips() {
        // single click = just clip; double click = clip AND keep recording, with a blink;
        // a 3 s hold shows the battery once power-off is moved to 5.5 s
        let rules = vec![
            click(1, When::Always, &[Effect::Clip]),
            click(
                2,
                When::Always,
                &[Effect::Clip, Effect::Start, Effect::Confirm],
            ),
            hold(30, &[Effect::ShowBattery]),
        ];
        assert!(encode(40, &rules).is_err());
        let b = encode(55, &rules).unwrap();
        assert_eq!(&b[..8], &[55, 0, 0x01, 0x01, 0x02, 0x23, 0x80 | 30, 0x40]);
        assert_eq!(decode(&b).unwrap(), (55, rules));
    }

    #[test]
    fn effects_decode_in_device_order() {
        let rules = vec![click(
            1,
            When::Idle,
            &[Effect::PrerollOff, Effect::Confirm, Effect::Start],
        )];
        let (_, back) = decode(&encode(40, &rules).unwrap()).unwrap();
        assert_eq!(
            back[0].effects,
            vec![Effect::Start, Effect::PrerollOff, Effect::Confirm]
        );
    }

    #[test]
    fn power_off_limits() {
        assert!(validate(30, &[]).is_ok());
        assert!(validate(60, &[]).is_ok());
        let e = validate(29, &[]).unwrap_err();
        assert_eq!(e.rule, POWER_OFF_RULE);
        assert_eq!(e.to_string(), "switching off takes a hold of 3 to 6 s");
        assert!(validate(61, &[]).is_err());
        assert_eq!(hold_max_tenths(40), 24);
        assert_eq!(hold_max_tenths(30), 14);
        assert_eq!(hold_max_tenths(60), 31);
        assert!(validate(30, &[hold(14, &[Effect::Confirm])]).is_ok());
        assert!(validate(30, &[hold(15, &[Effect::Confirm])]).is_err());
    }

    #[test]
    fn rejects_what_the_firmware_rejects() {
        let cases: Vec<Vec<Rule>> = vec![
            vec![click(0, When::Always, &[Effect::Clip])],
            vec![click(9, When::Always, &[Effect::Clip])],
            vec![hold(10, &[Effect::Clip])],
            vec![hold(25, &[Effect::Clip])],
            vec![click(1, When::Always, &[])],
            vec![click(1, When::Always, &[Effect::Start, Effect::Stop])],
            vec![click(
                1,
                When::Always,
                &[Effect::PrerollOn, Effect::PrerollToggle],
            )],
            vec![click(1, When::Always, &[Effect::Clip, Effect::Toggle])],
            vec![click(1, When::Always, &[Effect::Clip, Effect::Clip])],
            vec![
                click(1, When::Always, &[Effect::Clip]),
                click(1, When::Recording, &[Effect::Stop]),
            ],
            (1..=8)
                .map(|n| click(n, When::Always, &[Effect::Clip]))
                .collect(),
        ];
        for c in cases {
            assert!(validate(40, &c).is_err(), "{c:?}");
        }
        assert!(validate(
            40,
            &[click(
                3,
                When::Always,
                &[Effect::Confirm, Effect::ShowBattery]
            )]
        )
        .is_ok());
        assert!(validate(
            40,
            &[
                click(1, When::Idle, &[Effect::Clip]),
                click(1, When::Recording, &[Effect::Stop])
            ]
        )
        .is_ok());
        let e = validate(
            40,
            &[
                click(2, When::Always, &[Effect::Clip]),
                click(2, When::Idle, &[Effect::Stop]),
            ],
        )
        .unwrap_err();
        assert_eq!(e.rule, 1);
        assert_eq!(
            e.to_string(),
            "rule 2: a double click is already used by rule 1"
        );
    }

    #[test]
    fn json_shape_for_the_ui() {
        let r = click(
            2,
            When::Recording,
            &[Effect::Clip, Effect::Start, Effect::ShowBattery],
        );
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(
            j,
            r#"{"gesture":{"kind":"click","count":2},"when":"recording","effects":["clip","start","show_battery"]}"#
        );
    }
}
