//! The Droplet's button gesture map: what clicks and holds do, and how long a
//! hold switches it off.
//!
//! Mirrors the firmware's `gesture_map.h` (droplet-device, `firmware/droplet`),
//! format 3, sixteen bytes:
//!
//! ```text
//! byte 0   power-off hold, n x 100 ms, 30..=60 (mandatory; the countdown starts 1.5 s before)
//! then up to 5 rules of three bytes:
//! trigger  bit 7     kind: 0 clicks, 1 hold
//!          bits 6-5  when: 0 always, 1 only when not recording, 2 only while recording
//!          bits 4-0  clicks 1..=8, or hold of at least n x 100 ms, 11 up to one step
//!                    below the countdown (and at most 31)
//! actions  bit 0 clip; bits 2-1 recording (1 start, 2 stop, 3 start/stop);
//!          bits 4-3 preroll (1 on, 2 off, 3 on/off)
//! light    bits 3-0 colour (0 none, 1 battery, 2 red, 3 orange, 4 yellow, 5 green,
//!          6 cyan, 7 blue, 8 purple, 9 pink, 10 white); bits 5-4 blinks - 1;
//!          bits 7-6 length (0.1 s, 0.25 s, 0.6 s, 1.5 s glow)
//! ```
use serde::{Deserialize, Serialize};

pub const FORMAT: u8 = 3;
pub const MAP_BYTES: usize = 16;
const HDR: usize = 1;
const RULE_BYTES: usize = 3;
pub const MAX_RULES: usize = (MAP_BYTES - HDR) / RULE_BYTES;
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

/// The LED colour of a rule's light. `Battery` is the battery colour (green,
/// yellow or red).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    Battery,
    Red,
    Orange,
    Yellow,
    Green,
    Cyan,
    Blue,
    Purple,
    Pink,
    White,
}

impl Colour {
    pub const ALL: [Colour; 10] = [
        Colour::Battery,
        Colour::Red,
        Colour::Orange,
        Colour::Yellow,
        Colour::Green,
        Colour::Cyan,
        Colour::Blue,
        Colour::Purple,
        Colour::Pink,
        Colour::White,
    ];
    fn code(self) -> u8 {
        Colour::ALL.iter().position(|&c| c == self).unwrap() as u8 + 1
    }
}

/// How long each blink lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Length {
    /// 0.1 s
    Short,
    /// 0.25 s
    Medium,
    /// 0.6 s
    Long,
    /// 1.5 s
    Glow,
}

impl Length {
    const ALL: [Length; 4] = [Length::Short, Length::Medium, Length::Long, Length::Glow];
}

/// The LED's answer that a gesture was recognised: 1 to 4 blinks of a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Light {
    pub colour: Colour,
    pub blinks: u8,
    pub length: Length,
}

impl Light {
    fn byte(self) -> u8 {
        self.colour.code() | (self.blinks - 1) << 4 | (self.length as u8) << 6
    }
    fn from_byte(b: u8) -> Option<Option<Light>> {
        if b == 0 {
            return Some(None);
        }
        let colour = *Colour::ALL.get(((b & 0x0F) as usize).checked_sub(1)?)?;
        Some(Some(Light {
            colour,
            blinks: ((b >> 4) & 3) + 1,
            length: Length::ALL[(b >> 6) as usize],
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub gesture: Gesture,
    #[serde(default)]
    pub when: When,
    pub effects: Vec<Effect>,
    /// Shown when the gesture is recognised, before the effects' own signals.
    #[serde(default)]
    pub light: Option<Light>,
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
        if r.effects.is_empty() && r.light.is_none() {
            return Err(bad(i, "add an effect or a light"));
        }
        if let Some(l) = r.light {
            if !(1..=4).contains(&l.blinks) {
                return Err(bad(i, "a light blinks 1 to 4 times"));
            }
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
        let at = HDR + RULE_BYTES * i;
        out[at] = kind | when_code(r.when) << WHEN_SHIFT | n;
        out[at + 1] = r.effects.iter().fold(0, |a, e| a | e.bits());
        out[at + 2] = r.light.map_or(0, Light::byte);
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
    for (i, r) in bytes[HDR..HDR + RULE_BYTES * MAX_RULES]
        .chunks_exact(RULE_BYTES)
        .enumerate()
    {
        let (trig, act, light) = (r[0], r[1], r[2]);
        if trig == 0 {
            if bytes[HDR + RULE_BYTES * i..].iter().any(|&x| x != 0) {
                return Err(bad(i, "not a format 3 map (older firmware?)"));
            }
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
        if act & 0xE0 != 0 {
            return Err(bad(i, "unknown effect from the device (newer firmware?)"));
        }
        let light = Light::from_byte(light)
            .ok_or_else(|| bad(i, "unknown light colour from the device (newer firmware?)"))?;
        rules.push(Rule {
            gesture,
            when,
            effects: Effect::from_actions(act),
            light,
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
            light: None,
        },
        Rule {
            gesture: Gesture::Click { count: 2 },
            when: When::Idle,
            effects: vec![Effect::Clip],
            light: None,
        },
        Rule {
            gesture: Gesture::Click { count: 2 },
            when: When::Recording,
            effects: vec![Effect::Stop],
            light: None,
        },
        Rule {
            gesture: Gesture::Hold { tenths: 12 },
            when: When::Always,
            effects: vec![Effect::PrerollToggle],
            light: None,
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
            light: None,
        }
    }

    fn hold(tenths: u8, effects: &[Effect]) -> Rule {
        Rule {
            gesture: Gesture::Hold { tenths },
            when: When::Always,
            effects: effects.to_vec(),
            light: None,
        }
    }

    fn lit(mut r: Rule, colour: Colour, blinks: u8, length: Length) -> Rule {
        r.light = Some(Light {
            colour,
            blinks,
            length,
        });
        r
    }

    #[test]
    fn default_matches_firmware_bytes() {
        // GMAP_DEFAULT in firmware/droplet/include/gesture_map.h
        let b = encode(POWER_OFF_DEFAULT_TENTHS, &default_map()).unwrap();
        assert_eq!(
            &b[..13],
            &[40, 0x01, 0x06, 0, 0x22, 0x01, 0, 0x42, 0x04, 0, 0x8C, 0x18, 0]
        );
        assert!(b[13..].iter().all(|&x| x == 0));
        assert_eq!(decode(&b).unwrap(), (40, default_map()));
    }

    #[test]
    fn users_example_round_trips() {
        // single click = just clip (a green blink); double click = clip AND keep
        // recording (two blue blinks); a 3 s hold glows the battery colour once
        // power-off is moved to 5.5 s
        let rules = vec![
            lit(
                click(1, When::Always, &[Effect::Clip]),
                Colour::Green,
                1,
                Length::Medium,
            ),
            lit(
                click(2, When::Always, &[Effect::Clip, Effect::Start]),
                Colour::Blue,
                2,
                Length::Short,
            ),
            lit(hold(30, &[]), Colour::Battery, 1, Length::Glow),
        ];
        assert!(encode(40, &rules).is_err());
        let b = encode(55, &rules).unwrap();
        // same bytes as droplet_sync's test_gesture_map
        assert_eq!(
            &b[..10],
            &[55, 0x01, 0x01, 0x45, 0x02, 0x03, 0x17, 0x80 | 30, 0, 0xC1]
        );
        assert_eq!(decode(&b).unwrap(), (55, rules));
    }

    #[test]
    fn effects_decode_in_device_order() {
        let rules = vec![click(1, When::Idle, &[Effect::PrerollOff, Effect::Start])];
        let (_, back) = decode(&encode(40, &rules).unwrap()).unwrap();
        assert_eq!(back[0].effects, vec![Effect::Start, Effect::PrerollOff]);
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
        assert!(validate(30, &[hold(14, &[Effect::Clip])]).is_ok());
        assert!(validate(30, &[hold(15, &[Effect::Clip])]).is_err());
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
            vec![lit(
                click(1, When::Always, &[Effect::Clip]),
                Colour::Red,
                5,
                Length::Short,
            )],
            vec![
                click(1, When::Always, &[Effect::Clip]),
                click(1, When::Recording, &[Effect::Stop]),
            ],
            (1..=6)
                .map(|n| click(n, When::Always, &[Effect::Clip]))
                .collect(),
        ];
        for c in cases {
            assert!(validate(40, &c).is_err(), "{c:?}");
        }
        assert!(validate(
            40,
            &[lit(
                click(3, When::Always, &[]),
                Colour::Pink,
                4,
                Length::Glow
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
    fn rejects_format_2_and_unknown_colours() {
        // a 0.4.0 (format 2) map
        let v2 = [
            40, 0, 0x01, 0x06, 0x22, 0x01, 0x42, 0x04, 0x8C, 0x18, 0, 0, 0, 0, 0, 0,
        ];
        assert!(decode(&v2).is_err());
        let mut b = [0u8; MAP_BYTES];
        b[0] = 40;
        b[1] = 0x01;
        b[3] = 0x0B;
        assert!(decode(&b).is_err());
    }

    #[test]
    fn json_shape_for_the_ui() {
        let r = lit(
            click(2, When::Recording, &[Effect::Clip, Effect::Start]),
            Colour::Cyan,
            2,
            Length::Long,
        );
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(
            j,
            r#"{"gesture":{"kind":"click","count":2},"when":"recording","effects":["clip","start"],"light":{"colour":"cyan","blinks":2,"length":"long"}}"#
        );
        let back: Rule = serde_json::from_str(
            r#"{"gesture":{"kind":"hold","tenths":12},"effects":["preroll_toggle"]}"#,
        )
        .unwrap();
        assert_eq!(back, hold(12, &[Effect::PrerollToggle]));
    }
}
