//! The Droplet's button gesture map: what clicks and short holds do.
//!
//! Mirrors the firmware's `gesture_map.h` (droplet-device, `firmware/droplet`):
//! up to eight rules of two bytes, sixteen bytes in all.
//!
//! ```text
//! trigger  bit 7     kind: 0 clicks, 1 hold
//!          bits 6-5  when: 0 always, 1 only when not recording, 2 only while recording
//!          bits 4-0  clicks 1..=8, or hold of at least n x 100 ms, 11..=24
//! actions  0x01 clip, 0x02 start, 0x04 stop, 0x08 start/stop,
//!          0x10 preroll on, 0x20 preroll off, 0x40 preroll on/off
//! ```
//!
//! Holding 4 s always powers the Droplet off; that is not part of the map.
use serde::{Deserialize, Serialize};

pub const MAX_RULES: usize = 8;
pub const MAP_BYTES: usize = 2 * MAX_RULES;
pub const MAX_CLICKS: u8 = 8;
pub const HOLD_MIN_TENTHS: u8 = 11;
pub const HOLD_MAX_TENTHS: u8 = 24;
pub const POWER_OFF_TENTHS: u8 = 40;

const KIND_HOLD: u8 = 0x80;
const WHEN_SHIFT: u8 = 5;
const N_MASK: u8 = 0x1F;

/// What the wearer does with the button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Gesture {
    /// `count` clicks in a row (each under 1 s, less than 0.4 s apart).
    Click { count: u8 },
    /// Held, then let go after at least `tenths` x 0.1 s (and before 2.5 s).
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
}

impl Effect {
    pub const ALL: [Effect; 7] = [
        Effect::Clip,
        Effect::Start,
        Effect::Stop,
        Effect::Toggle,
        Effect::PrerollOn,
        Effect::PrerollOff,
        Effect::PrerollToggle,
    ];

    pub fn bit(self) -> u8 {
        match self {
            Effect::Clip => 0x01,
            Effect::Start => 0x02,
            Effect::Stop => 0x04,
            Effect::Toggle => 0x08,
            Effect::PrerollOn => 0x10,
            Effect::PrerollOff => 0x20,
            Effect::PrerollToggle => 0x40,
        }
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

/// Why a map can't go to the device. `rule` is the index of the offending rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("rule {}: {message}", rule + 1)]
pub struct MapError {
    pub rule: usize,
    pub message: String,
}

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
pub fn validate(rules: &[Rule]) -> Result<(), MapError> {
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
            Gesture::Hold { tenths } if !(HOLD_MIN_TENTHS..=HOLD_MAX_TENTHS).contains(&tenths) => {
                return Err(bad(
                    i,
                    "a hold is 1.1 to 2.4 s (from 2.5 s the Droplet counts down to off)",
                ));
            }
            _ => {}
        }
        if r.effects.is_empty() {
            return Err(bad(i, "add at least one effect"));
        }
        let mut seen = 0u8;
        for e in &r.effects {
            if seen & e.bit() != 0 {
                return Err(bad(i, "the same effect twice"));
            }
            seen |= e.bit();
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
pub fn encode(rules: &[Rule]) -> Result<[u8; MAP_BYTES], MapError> {
    validate(rules)?;
    let mut out = [0u8; MAP_BYTES];
    for (i, r) in rules.iter().enumerate() {
        let (kind, n) = match r.gesture {
            Gesture::Click { count } => (0, count),
            Gesture::Hold { tenths } => (KIND_HOLD, tenths),
        };
        out[2 * i] = kind | when_code(r.when) << WHEN_SHIFT | n;
        out[2 * i + 1] = r.effects.iter().fold(0, |a, e| a | e.bit());
    }
    Ok(out)
}

/// Unpacks the device's 16 bytes. Effects come out in the order the device runs them.
pub fn decode(bytes: &[u8]) -> Result<Vec<Rule>, MapError> {
    let mut rules = Vec::new();
    for (i, pair) in bytes.chunks_exact(2).take(MAX_RULES).enumerate() {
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
        if act & !0x7F != 0 {
            return Err(bad(i, "unknown effect from the device (newer firmware?)"));
        }
        let effects = Effect::ALL
            .iter()
            .copied()
            .filter(|e| act & e.bit() != 0)
            .collect();
        rules.push(Rule {
            gesture,
            when,
            effects,
        });
    }
    validate(&rules)?;
    Ok(rules)
}

/// Today's firmware behaviour, the map a Droplet ships with.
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

    #[test]
    fn default_matches_firmware_bytes() {
        // GMAP_DEFAULT in firmware/droplet/include/gesture_map.h
        let b = encode(&default_map()).unwrap();
        assert_eq!(&b[..8], &[0x01, 0x08, 0x22, 0x01, 0x42, 0x04, 0x8C, 0x40]);
        assert!(b[8..].iter().all(|&x| x == 0));
        assert_eq!(decode(&b).unwrap(), default_map());
    }

    #[test]
    fn users_example_round_trips() {
        // single click = just clip; double click = clip AND keep recording
        let rules = vec![
            click(1, When::Always, &[Effect::Clip]),
            click(2, When::Always, &[Effect::Clip, Effect::Start]),
        ];
        let b = encode(&rules).unwrap();
        assert_eq!(&b[..4], &[0x01, 0x01, 0x02, 0x03]);
        assert_eq!(decode(&b).unwrap(), rules);
    }

    #[test]
    fn effects_decode_in_device_order() {
        let rules = vec![click(1, When::Idle, &[Effect::PrerollOff, Effect::Start])];
        let back = decode(&encode(&rules).unwrap()).unwrap();
        assert_eq!(back[0].effects, vec![Effect::Start, Effect::PrerollOff]);
    }

    #[test]
    fn rejects_what_the_firmware_rejects() {
        let cases: Vec<Vec<Rule>> = vec![
            vec![click(0, When::Always, &[Effect::Clip])],
            vec![click(9, When::Always, &[Effect::Clip])],
            vec![Rule {
                gesture: Gesture::Hold { tenths: 10 },
                when: When::Always,
                effects: vec![Effect::Clip],
            }],
            vec![Rule {
                gesture: Gesture::Hold { tenths: 25 },
                when: When::Always,
                effects: vec![Effect::Clip],
            }],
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
            (1..=9)
                .map(|n| click(n.min(8), When::Always, &[Effect::Clip]))
                .collect(),
        ];
        for c in cases {
            assert!(validate(&c).is_err(), "{c:?}");
        }
        assert!(validate(&[]).is_ok());
        assert!(validate(&[
            click(1, When::Idle, &[Effect::Clip]),
            click(1, When::Recording, &[Effect::Stop])
        ])
        .is_ok());
        let e = validate(&[
            click(2, When::Always, &[Effect::Clip]),
            click(2, When::Idle, &[Effect::Stop]),
        ])
        .unwrap_err();
        assert_eq!(e.rule, 1);
        assert_eq!(
            e.to_string(),
            "rule 2: a double click is already used by rule 1"
        );
    }

    #[test]
    fn json_shape_for_the_ui() {
        let r = click(2, When::Recording, &[Effect::Clip, Effect::Start]);
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(
            j,
            r#"{"gesture":{"kind":"click","count":2},"when":"recording","effects":["clip","start"]}"#
        );
    }
}
